//! Plug-ins in the input window (08-plugins, pull request 2): the plug-in rows a typed keyword brings up, the open
//! plug-in's panel, and what passes between the panel and the plug-in.
//!
//! A plug-in runs in `ft-plugin-host`'s [`Session`], on a thread of its own ([`Running`]); this module carries out
//! the session's [`Action`]s (a tree to draw, a picture, a notice, a file to read or write, a folder to show, a
//! close) and hands it the person's input, the panel's events and the files dropped on the panel. The installed
//! plug-ins come from the data folder's `plugins/<id>/` ([`Installed`]); the test builds add the mock ([`mock`]).
//!
//! **Rows.** Keywords, names, ids and bilingual terms can find a plug-in. Exact matches select the
//! first row. A first-word match passes the rest to the plug-in, while a whole-name match consumes the line.
//! At most [`MAX_ROWS`] show, and the session gives them its lines ([`rows_shown`]). The rows and the
//! session's picks make one column for the arrow keys ([`move_selection`]).
//!
//! **Panel.** While a panel is open the input box is the plug-in's (the chip shows the plug-in's name, every change
//! of the text is sent as `Input`), the session is left as it was, and Esc or Backspace on an empty box closes the
//! panel; the window's hide closes it too. Closing tells the plug-in (`Close`) when it is idle and stops it
//! ([`Stop`]) when it is at work, and a plug-in that does not finish its `Close` in [`CLOSE_GRACE`] is stopped then:
//! the plug-in's thread always ends within a fuel slice of that. A plug-in that runs out of time
//! (`Trap::Time`) leaves its panel up with 插件处理超时，已停止 until the person closes it; any other fault stops
//! it and closes the panel, as the design says. The panel's events are checked against the tree on screen before
//! they are handed on ([`event_fits`]).
//!
//! **Threads.** The plug-in's own thread runs the session; files are read, written and decoded, and folders shown, on
//! the plug-ins' I/O thread, and HTTP requests go out on their HTTP thread (through the update module's WinHTTP, no
//! redirect followed), within limits per panel; a closed panel's request is cancelled. They wake the window's
//! thread, which takes the results ([`Plugins::poll`]). Nothing here blocks the window's thread on a plug-in.
//!
//! **Installed plug-ins** are read at the start and again after `app::plugins_changed` ([`Plugins::rescan`], on a
//! thread of its own): the rows follow, and an open panel whose plug-in was removed or switched off closes with the
//! plug-in stopped.
//!
//! **Writes** go next to the dropped file the plug-in names (`beside`), or into the person's Downloads folder; never
//! over a file that is there (a name taken gets ` (1)`, ` (2)`...), and each carries the mark of the web
//! (`Zone.Identifier`, `ZoneId=3`); a file that cannot carry it is removed and the write answered `failed`.
//!
//! Plug-ins PR 3: the store, wired into the app. The formats and the file steps are `ft_plugin_store`'s; this module
//! keeps the state (the index last fetched, the installed plug-ins, `plugins.json`), runs the network steps on a
//! short-lived thread through the update module's WinHTTP and CNG adapters, and answers the two pages' hooks and the
//! 常规 page's switch. After the update, the second code of the launcher that reaches a network, and it reaches the
//! plug-in repository's releases alone ([`ft_plugin_store::RELEASES`]; a test build may be pointed at a loopback
//! server of the test's own).
//!
//! When it connects: only when the store page is opened, 刷新 or 检查插件更新 is pressed, or 安装 or 更新 is pressed, and
//! only while 允许连接插件商店 is on. A development build (03's gate, as the update module places it) and a build
//! without the public key never connect and say so. Nothing is fetched on a clock. Leaving the 插件 pages stops an
//! index fetch under way; turning 允许连接插件商店 off stops any step under way, the index or a package. Either way no
//! request (and no further hop of a redirect) is sent after the stop, and what the step brought is dropped: nothing
//! is installed from a download stopped by the switch. Every request goes through
//! [`http::get_guarded`]: a redirect is followed only to GitHub's hosts over `https` ([`index::may_redirect_to`]),
//! at most [`index::MAX_REDIRECTS`] of them, each hop checked before it is requested.
//!
//! What is believed: an index whose signature verifies with the release key over the bytes as served, and a
//! package whose size and SHA-256 are the index's and whose manifest says what the index said. Anything else is
//! refused with a line on the page and nothing on disk.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ft_common::concepts::{plugin_phrases, plugin_synonyms};
use ft_common::han::simplify;
use ft_common::matcher::{Form, Matcher, Tier};
use ft_common::name::IndexedName;
use ft_common::text::Query;
use ft_plugin_core::url;
use ft_plugin_core::version::Version;
use ft_plugin_store::index::{self, Entry, Index};
use ft_plugin_store::install::{self, Found, Fs, Removed, StdFs};
use ft_plugin_store::package::{self, Package};
use ft_plugin_store::record::{self, Record};
use ft_plugin_store::text;
use ft_update_core::key::PUBLIC_KEY;
use ft_update_core::policy::{self, Place};
use ft_update_win::http::{self, FetchError, Response};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

use crate::centre as settings;
use crate::centre::plugins::{BrokenNow, IndexNow, InstalledNow, PluginsAct, PluginsNow};
use crate::util::log;

use std::collections::{BTreeSet, HashMap, VecDeque};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, AtomicUsize};
use std::sync::mpsc;

use ft_plugin_core::manifest::Plugin;
use ft_plugin_core::protocol::{FileId, FileOutcome, Header, HttpOutcome, Level, Method, PictureId, RequestId, WriteOutcome};
use ft_plugin_core::ui::{self as pui, Kind, Node, TextStyle, Tree};
use ft_plugin_core::url::Url;
use ft_plugin_core::wire::{HEADER, MAX_JSON, MAX_PAYLOAD};
use ft_plugin_host::{Action, Dropped, Engine, Fault, Limits, LoadError, Session, Stop, Trap};
use ft_ui::input_window::{Line as SceneLine, Marked};
use ft_ui::picture::Picture;
use ft_ui::plugin_panel::{self, Notice, PanelEvent, PanelScene};

#[cfg(any(test, feature = "desktop-tests"))]
pub mod mock;

/// A plug-in at work on its own thread: `ft-plugin-host`'s [`Session`], or the mock of the test builds. The calls
/// are the session's own; each returns what the program is to do, or the fault that stopped the plug-in.
pub trait Running: Send {
    fn input(&mut self, text: &str) -> Result<Vec<Action>, Fault>;
    fn event(&mut self, event: pui::Event) -> Result<Vec<Action>, Fault>;
    fn drop_files(&mut self, zone: &str, files: Vec<Dropped>) -> Result<Vec<Action>, Fault>;
    fn file_read(&mut self, request: RequestId, outcome: FileOutcome, bytes: Vec<u8>) -> Result<Vec<Action>, Fault>;
    fn written(&mut self, request: RequestId, outcome: Result<PathBuf, WriteOutcome>) -> Result<Vec<Action>, Fault>;
    fn http(&mut self, request: RequestId, outcome: HttpOutcome, body: Vec<u8>) -> Result<Vec<Action>, Fault>;
    fn close(&mut self) -> Result<Vec<Action>, Fault>;
    /// The bytes of a picture the plug-in sent.
    fn picture(&self, id: PictureId) -> Option<Vec<u8>>;
    /// A file dropped on the panel, by the number the plug-in knows it by.
    fn file(&self, id: FileId) -> Option<Dropped>;
}

impl Running for Session {
    fn input(&mut self, text: &str) -> Result<Vec<Action>, Fault> {
        Session::input(self, text)
    }
    fn event(&mut self, event: pui::Event) -> Result<Vec<Action>, Fault> {
        Session::event(self, event)
    }
    fn drop_files(&mut self, zone: &str, files: Vec<Dropped>) -> Result<Vec<Action>, Fault> {
        Session::drop_files(self, zone, files)
    }
    fn file_read(&mut self, request: RequestId, outcome: FileOutcome, bytes: Vec<u8>) -> Result<Vec<Action>, Fault> {
        Session::file_read(self, request, outcome, bytes)
    }
    fn written(&mut self, request: RequestId, outcome: Result<PathBuf, WriteOutcome>) -> Result<Vec<Action>, Fault> {
        Session::written(self, request, outcome)
    }
    fn http(&mut self, request: RequestId, outcome: HttpOutcome, body: Vec<u8>) -> Result<Vec<Action>, Fault> {
        Session::http(self, request, outcome, body)
    }
    fn close(&mut self) -> Result<Vec<Action>, Fault> {
        Session::close(self)
    }
    fn picture(&self, id: PictureId) -> Option<Vec<u8>> {
        Session::picture(self, id).map(<[u8]>::to_vec)
    }
    fn file(&self, id: FileId) -> Option<Dropped> {
        Session::file(self, id).cloned()
    }
}

/// What starts a plug-in, run on the plug-in's own thread (the module is read and compiled there, never on the
/// window's): under the [`Stop`] the window keeps, it gives the running plug-in and the actions of its `Open`.
pub type Opener = Box<dyn FnOnce(Stop) -> Result<(Box<dyn Running>, Vec<Action>), Fault> + Send>;

/// The plug-ins there are to run. `Send`: a rescan reads them on a thread of its own ([`Plugins::rescan`]).
pub trait Runtime: Send {
    /// The plug-ins, in the order their rows show.
    fn plugins(&self) -> &[Plugin];
    /// The icon's encoded bytes (PNG) for the plug-in with this id, if it has one.
    fn icon(&self, id: &str) -> Option<Vec<u8>>;
    /// How to start the plug-in with this id, or none when there is no such plug-in.
    fn opener(&self, id: &str) -> Option<Opener>;
}

/// The longest the list of the plug-ins switched off may be: as long as a `plugin.json` may be (design.md, section 2).
const MAX_MANIFEST: u64 = 64 << 10;
/// The longest icon read for a row.
const MAX_ICON: u64 = 1 << 20;
/// The list of the plug-ins the person switched off, in the data folder's `plugins/` folder: one id a line.
pub const DISABLED_FILE: &str = "disabled.txt";

/// The plug-ins installed in the data folder, as the store finds them (`ft_plugin_store::install::scan`, so a folder
/// the 插件 pages show as one that does not load is no row here): `plugins/<id>/plugin.json` beside its module, each
/// manifest read and checked, its id the folder's name, its module there; not on the list of the ones switched off
/// ([`Disabled`]); with the keywords the person chose on the 已安装 page (`plugins.json`) when they belong to this
/// installation. Read at the start and on each rescan; the session checks the manifest again when it opens one.
pub struct Installed {
    engine: Arc<Engine>,
    limits: Limits,
    plugins: Vec<Plugin>,
    folders: Vec<PathBuf>,
}

impl Installed {
    /// The plug-ins in the data folder, the list of the ones switched off read for the first time (the tests).
    #[cfg(test)]
    pub fn scan(data_dir: &Path, limits: Limits) -> Installed {
        Installed::scan_with(data_dir, limits, &Disabled::default())
    }

    /// The plug-ins in the data folder, the list of the ones switched off read again through `off`, which keeps the
    /// last list read when this read fails.
    pub fn scan_with(data_dir: &Path, limits: Limits, off: &Disabled) -> Installed {
        let root = install::folder(data_dir);
        let off = off.read(&root);
        // The person's keywords: `plugins.json` as the store wrote it; none when it cannot be read.
        let record = match install::read_record(&StdFs, &data_dir.join(record::FILE)) {
            Ok(Ok(r)) => Some(r),
            _ => None,
        };
        let listed = match install::scan(&StdFs, &root) {
            Ok(listed) => listed,
            Err(e) => {
                if e.kind() != std::io::ErrorKind::NotFound {
                    log(&format!("plugins: {} could not be read ({e}); no plug-in loaded", root.display()));
                }
                Vec::new()
            }
        };
        let mut found: Vec<(Plugin, PathBuf)> = Vec::new();
        for f in listed {
            match f.plugin {
                Err(why) => log(&format!("plugins: {}: {why}; not loaded", f.id)),
                Ok(p) if off.contains(&p.id) => log(&format!("plugins: {}: switched off", f.id)),
                Ok(mut p) => {
                    if let Some(k) = record.as_ref().and_then(|r| chosen_keywords(r, &f.id, f.mark.as_deref())) {
                        p.keywords = k;
                    }
                    found.push((p, install::plugin_dir(&root, &f.id)));
                }
            }
        }
        found.sort_by(|a, b| a.0.id.cmp(&b.0.id));
        let (plugins, folders) = found.into_iter().unzip();
        Installed { engine: Arc::new(Engine::new()), limits, plugins, folders }
    }

    fn folder(&self, id: &str) -> Option<(&Plugin, &PathBuf)> {
        self.plugins.iter().zip(&self.folders).find(|(p, _)| p.id == id)
    }
}

/// The keywords the person chose for plug-in `id` on the 已安装 page, when its settings belong to the installation
/// on disk (they name its mark, `install`) and pass the store's check of keywords again; none when they are the
/// manifest's or another installation's, or do not pass.
fn chosen_keywords(record: &Record, id: &str, mark: Option<&str>) -> Option<Vec<String>> {
    let s = record.settings(id);
    (s.install.is_some() && s.install.as_deref() == mark).then_some(s.keywords).flatten().filter(|k| record::check_keywords(k).is_ok())
}

/// The whole file, when it is a file of at most `max` bytes.
fn read_bounded(path: &Path, max: u64) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let meta = file.metadata().map_err(|e| e.to_string())?;
    if !meta.is_file() {
        return Err("not a file".into());
    }
    if meta.len() > max {
        return Err(format!("larger than {max} bytes"));
    }
    let mut bytes = Vec::new();
    file.take(max + 1).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    if bytes.len() as u64 > max {
        return Err(format!("larger than {max} bytes"));
    }
    Ok(bytes)
}

/// The ids of the plug-ins switched off: `plugins/disabled.txt`, one id a line (blanks around it and empty lines
/// left out); none when the file is not there. Why not, when it is there and cannot be read or is longer than a
/// manifest may be.
pub fn read_switched_off(plugins_dir: &Path) -> Result<BTreeSet<String>, String> {
    let path = plugins_dir.join(DISABLED_FILE);
    match std::fs::symlink_metadata(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(BTreeSet::new()),
        Err(e) => return Err(e.to_string()),
        Ok(_) => {}
    }
    let bytes = read_bounded(&path, MAX_MANIFEST)?;
    Ok(String::from_utf8_lossy(&bytes).lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).collect())
}

/// The list of the plug-ins switched off as last read. A read that fails (the file locked while the store writes
/// it, or past its limit) keeps the last list read, with the reason in the log, rather than switching every
/// plug-in on; before any list was read, that is no plug-in switched off.
#[derive(Default)]
pub struct Disabled(std::sync::Mutex<BTreeSet<String>>);

impl Disabled {
    pub fn read(&self, plugins_dir: &Path) -> BTreeSet<String> {
        let mut last = self.0.lock().unwrap_or_else(|e| e.into_inner());
        match read_switched_off(plugins_dir) {
            Ok(off) => *last = off,
            Err(why) => log(&format!("plugins: {DISABLED_FILE} could not be read ({why}); the last list read stays")),
        }
        last.clone()
    }
}

impl Runtime for Installed {
    fn plugins(&self) -> &[Plugin] {
        &self.plugins
    }

    fn icon(&self, id: &str) -> Option<Vec<u8>> {
        let (p, folder) = self.folder(id)?;
        read_bounded(&folder.join(p.icon.as_ref()?), MAX_ICON).ok()
    }

    fn opener(&self, id: &str) -> Option<Opener> {
        let (plugin, folder) = self.folder(id)?;
        let (plugin, wasm, engine, limits) = (plugin.clone(), folder.join(&plugin.entry), self.engine.clone(), self.limits);
        Some(Box::new(move |stop: Stop| {
            if stop.is_stopped() {
                return Err(Fault::Trap(Trap::Cancelled));
            }
            let bytes = read_bounded(&wasm, limits.wasm_bytes as u64).map_err(|e| match std::fs::metadata(&wasm) {
                Ok(m) if m.len() > limits.wasm_bytes as u64 => Fault::Load(LoadError::TooLarge(m.len() as usize)),
                _ => Fault::Load(LoadError::Invalid(format!("the module could not be read: {e}"))),
            })?;
            // Stopped while the module was read (the store withdrew the plug-in to change its files): nothing opens.
            if stop.is_stopped() {
                return Err(Fault::Trap(Trap::Cancelled));
            }
            let (session, actions) = Session::open_with(&engine, plugin, &bytes, limits, stop)?;
            Ok((Box::new(session) as Box<dyn Running>, actions))
        }))
    }
}

/// Several runtimes' plug-ins as one list, in order (the test builds: the installed ones and the mock). A plug-in id
/// a runtime before has is not listed again.
#[cfg(any(test, feature = "desktop-tests"))]
pub struct Chain {
    plugins: Vec<Plugin>,
    parts: Vec<Box<dyn Runtime>>,
}

#[cfg(any(test, feature = "desktop-tests"))]
impl Chain {
    pub fn new(parts: Vec<Box<dyn Runtime>>) -> Chain {
        let mut plugins: Vec<Plugin> = Vec::new();
        for part in &parts {
            plugins.extend(part.plugins().iter().filter(|p| !plugins.iter().any(|q| q.id == p.id)).cloned().collect::<Vec<_>>());
        }
        Chain { plugins, parts }
    }

    fn part(&self, id: &str) -> Option<&dyn Runtime> {
        self.parts.iter().find(|r| r.plugins().iter().any(|p| p.id == id)).map(|b| &**b)
    }
}

#[cfg(any(test, feature = "desktop-tests"))]
impl Runtime for Chain {
    fn plugins(&self) -> &[Plugin] {
        &self.plugins
    }
    fn icon(&self, id: &str) -> Option<Vec<u8>> {
        self.part(id)?.icon(id)
    }
    fn opener(&self, id: &str) -> Option<Opener> {
        self.part(id)?.opener(id)
    }
}

/// What the I/O threads reach of the system: the Downloads folder for writes, Explorer for 打开所在文件夹, and the
/// system's HTTP for a plug-in's requests (answered `None` when the request was cancelled: its panel closed). The
/// tests put their own in.
#[derive(Clone)]
pub struct System {
    pub downloads: Arc<dyn Fn() -> Option<PathBuf> + Send + Sync>,
    pub reveal: Arc<dyn Fn(&Path) + Send + Sync>,
    pub http: Http,
}

/// The system's HTTP: the request and whether it was cancelled, to the answer and its body (`None`: cancelled).
pub type Http = Arc<dyn Fn(&HttpJob, &dyn Fn() -> bool) -> Option<(HttpOutcome, Vec<u8>)> + Send + Sync>;

impl System {
    pub fn real() -> System {
        let agent = ft_update_core::manifest::user_agent(super::update::version());
        System {
            downloads: Arc::new(downloads_folder),
            reveal: Arc::new(reveal_in_folder),
            http: Arc::new(move |job: &HttpJob, cancelled: &dyn Fn() -> bool| {
                // The session let only `https` to a listed host through; anything else is refused here too.
                if !job.target.secure {
                    return Some((HttpOutcome::Refused, Vec::new()));
                }
                // A test build reaches no network (the update's rule 2): nothing is sent.
                if cfg!(feature = "desktop-tests") {
                    log(&format!("plugins: a request to {}: a test build reaches no network; answered unreachable", job.target.host));
                    return Some((HttpOutcome::Unreachable, Vec::new()));
                }
                send_http(job, &agent, cancelled)
            }),
        }
    }
}

/// A plug-in's HTTP request as the session let it through: `target` is the address as `ft_plugin_core::url` read it,
/// its host one the manifest lists.
#[derive(Clone, Debug)]
pub struct HttpJob {
    pub method: Method,
    pub target: Url,
    pub headers: Vec<Header>,
    pub body: Vec<u8>,
}

/// The longest response body a plug-in is handed: the payload the host's [`Limits`] give a frame (the session turns
/// a longer one into `too_large` too), so a longer body is not even kept.
fn response_limit() -> usize {
    Limits::default().frame_bytes.saturating_sub(HEADER + MAX_JSON).min(MAX_PAYLOAD)
}

/// The request through the update module's WinHTTP ([`ft_update_win::http::plugin_request`]: no redirect followed,
/// no cookie, no sign-in), answered as the protocol says: the status, headers and body whatever the status;
/// `too_large` past the body's limit; `unreachable` for no connection, no name, a TLS failure or a timeout. `None`
/// when `cancelled` said so on the way. The address is not logged (its query may hold a key), only its host.
pub fn send_http(job: &HttpJob, user_agent: &str, cancelled: &dyn Fn() -> bool) -> Option<(HttpOutcome, Vec<u8>)> {
    use ft_update_win::http::{plugin_request, FetchError};
    match plugin_request(&job.target, job.method, &job.headers, &job.body, user_agent, response_limit(), cancelled) {
        Ok(r) => Some((HttpOutcome::Response { status: r.status, headers: r.headers }, r.body)),
        Err(FetchError::Cancelled) => None,
        Err(FetchError::TooLarge) => Some((HttpOutcome::TooLarge, Vec::new())),
        Err(FetchError::Url) => Some((HttpOutcome::Refused, Vec::new())),
        Err(e) => {
            log(&format!("plugins: a request to {} did not get an answer ({e:?})", job.target.host));
            Some((HttpOutcome::Unreachable, Vec::new()))
        }
    }
}

/// The person's Downloads folder (the known folder `FOLDERID_Downloads`).
fn downloads_folder() -> Option<PathBuf> {
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{FOLDERID_Downloads, SHGetKnownFolderPath, KF_FLAG_DEFAULT};
    // SAFETY: the returned string is the shell's, read once and freed with the COM allocator.
    unsafe {
        let p = SHGetKnownFolderPath(&FOLDERID_Downloads, KF_FLAG_DEFAULT, None).ok()?;
        let path = p.to_string().ok().map(PathBuf::from);
        CoTaskMemFree(Some(p.0 as *const _));
        path
    }
}

/// 打开所在文件夹: the file's folder in Explorer with the file selected (`SHOpenFolderAndSelectItems`); the file
/// itself is never opened. On the I/O thread, which has a COM apartment.
fn reveal_in_folder(path: &Path) {
    use ft_actions_win::System as _;
    // A test build's system shows local folders for real too.
    #[cfg(feature = "desktop-tests")]
    let outcome = ft_actions_win::Recorder::default().select_in_folder(path);
    #[cfg(not(feature = "desktop-tests"))]
    let outcome = ft_actions_win::Shell.select_in_folder(path);
    if !matches!(outcome, ft_actions_win::Outcome::Done) {
        log(&format!("plugins: the folder of a written file could not be shown ({outcome:?})"));
    }
}

/// How long a plug-in told to close may take over its `Close` before it is stopped.
pub const CLOSE_GRACE: Duration = Duration::from_secs(2);
/// What the panel says when its plug-in ran past the host's time for one message.
pub const TIMED_OUT: &str = "插件处理超时，已停止";
/// What the panel says when its plug-in was stopped by the program while the panel stayed.
pub const CANCELLED: &str = "插件已停止";
/// What the panel shows while its plug-in starts and has sent no tree yet.
const STARTING: &str = "正在打开插件…";

/// A dropped picture file larger than this is not decoded for a `picture` component (it can still be read by the
/// plug-in).
const MAX_PICTURE_FILE: u64 = 64 << 20;
/// The second line of a plug-in's row, before the keyword.
const ROW_PREFIX: &str = "插件 · ";
/// The most plug-in rows the result area shows above the session's lines.
pub const MAX_ROWS: usize = 3;
/// The bytes of files being read for the open plug-in at once: a read that would go past it is answered `failed`
/// at once instead of waiting. One file as large as a frame's payload may be on its way.
const MAX_READING: u64 = MAX_PAYLOAD as u64;
/// Reads on their way at once, whatever their sizes.
const MAX_READS: usize = 16;
/// HTTP requests on their way at once for the open plug-in (they go out one after another), and the bytes of their
/// bodies together: a request past either is answered `unreachable` at once instead of waiting.
const MAX_REQUESTS: usize = 8;
const MAX_SENDING: u64 = MAX_PAYLOAD as u64;
/// The bytes the open plug-in's pictures may hold, decoded or being decoded (a picture being decoded counts as the
/// largest a decode gives, plus the encoded bytes it waits with). A picture the plug-in sends past it is not
/// shown; a dropped file past it waits until pictures go.
const MAX_PICTURE_BYTES: u64 = 64 << 20;
/// Dropped files being decoded at once; the others the tree shows wait for these.
const MAX_DECODING: usize = 4;
/// What a picture being decoded counts for until it is done: the largest a decode gives.
const DECODE_RESERVE: u64 = (ft_ui::picture::MAX_SIDE as u64) * (ft_ui::picture::MAX_SIDE as u64) * 4;
/// The most a picture the plug-in sends may take to decode (its width × height × 4, as its header says): one past it
/// is not decoded at all.
const MAX_SENT_DECODE: u64 = ft_ui::picture::SENT_BYTES;
/// HTTP answers handed to the plug-in's thread and not yet taken by its session, their bodies together: an answer
/// past it is told `too_large` and its body let go.
const MAX_RECEIVING: u64 = MAX_PAYLOAD as u64;
/// Writes on their way at once, and their bytes together: a write past either is answered `failed` at once.
const MAX_WRITES: usize = 16;
const MAX_WRITING: u64 = MAX_PAYLOAD as u64;
/// The most bytes the host holds for one plug-in at any time, of everything its [`Books`] count: files read and not
/// yet taken, requests' bodies, answers not yet taken, writes, pictures. Less than the limits above together: any one
/// of them may be used up to its own limit, not all at once. A piece past it is refused as one past its own limit is.
const MAX_HELD: u64 = 2 * MAX_PAYLOAD as u64;
/// A drop's paths looked at, and files handed on, at most.
const MAX_LOOKED: usize = 4096;
const MAX_DROPPED: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum MatchOn {
    Keyword,
    Name,
    Alias,
}

/// A plug-in's row for the typed text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Match {
    /// Into [`Runtime::plugins`].
    pub index: usize,
    pub on: MatchOn,
    /// Only a match on the first word leaves input for the plug-in.
    pub pass_rest: bool,
    /// Keyword or alternate lookup term for the second line.
    pub keyword: String,
    /// An exact literal match selects the row.
    pub exact: bool,
    /// Character offsets in the matched name or second-line term.
    pub marks: Vec<u32>,
}

/// The first word of the text and what follows it.
fn split_word(text: &str) -> (&str, &str) {
    let text = text.trim_start();
    let end = text.find(char::is_whitespace).unwrap_or(text.len());
    (&text[..end], text[end..].trim_start())
}

/// Keep the best match per plug-in. Ties keep declaration order within a plug-in
/// and installation order across plug-ins.
pub fn matches(plugins: &[Plugin], text: &str) -> Vec<Match> {
    let (word, rest) = split_word(text);
    let Some(first) = Query::parse(&simplify(word)) else { return Vec::new() };
    let whole = (!rest.is_empty()).then(|| Query::parse(&simplify(text.trim()))).flatten();
    let mut matcher = Matcher::new();
    let infer_first = first.chars.len() >= 2 || !first.key.is_ascii();
    let mut found = Vec::new();
    for (index, p) in plugins.iter().enumerate() {
        let mut best = None;
        let mut consider = |on: MatchOn, candidate: &str, query: &Query, pass_rest: bool| {
            let Some(m) = matcher.match_name(query, &IndexedName::new(&simplify(candidate))) else { return };
            let exact = m.tier == Tier::Exact && m.form == Form::Literal;
            let rank = (!exact, on, m.tier, m.jumps, m.start, m.alt);
            if best.as_ref().is_none_or(|(prev, _)| rank < *prev) {
                let keyword = if on == MatchOn::Name { p.keywords.first().unwrap_or(&p.id).clone() } else { candidate.to_owned() };
                best = Some((rank, Match { index, on, pass_rest, keyword, exact, marks: m.highlights }));
            }
        };
        for kw in &p.keywords {
            consider(MatchOn::Keyword, kw, &first, true);
        }
        consider(MatchOn::Name, &p.name, whole.as_ref().unwrap_or(&first), rest.is_empty());
        consider(MatchOn::Alias, &p.id, &first, true);
        if infer_first || whole.is_some() {
            let terms = plugin_synonyms(&p.id, &p.name, &p.keywords, &p.description);
            if let Some(q) = &whole {
                for term in plugin_phrases(&terms).iter().chain(&terms) {
                    consider(MatchOn::Alias, term, q, false);
                }
            }
            if infer_first {
                for term in terms {
                    consider(MatchOn::Alias, term, &first, true);
                }
            }
        }
        if let Some(hit) = best {
            found.push(hit);
        }
    }
    found.sort_by_key(|(rank, m)| (*rank, m.index));
    found.into_iter().map(|(_, m)| m).collect()
}

/// How many plug-in rows show above the session's lines when `found` match and the placement has `max_lines`: at
/// most [`MAX_ROWS`], and always a line left for the session's own.
pub fn rows_shown(found: usize, max_lines: usize) -> usize {
    found.min(MAX_ROWS).min(max_lines.saturating_sub(1))
}

/// What the typed text gives the plug-in as its first input when its row is opened: what follows the keyword.
pub fn rest_of(text: &str) -> String {
    split_word(text).1.to_string()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Arrow {
    Up,
    Down,
}

/// What an arrow key does when plug-in rows stand above the session's picks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Move {
    /// The plug-in rows' selection becomes this (`None`: the session's own selection shows again), and the session
    /// is not told the key.
    Select(Option<usize>),
    /// The session takes the key; the plug-in rows stay unselected.
    Session,
    /// The session takes the key (it wraps its selection round), then the plug-in rows' selection becomes this.
    SessionThen(Option<usize>),
}

/// One column of `rows` plug-in rows over the session's `picks` picks: the arrow keys walk it round and round.
/// `selected` is the plug-in rows' selection (`None`: the session's shows); while it is `Some`, the session's
/// selection is its first pick, which is where every way into the rows leaves it.
pub fn move_selection(arrow: Arrow, selected: Option<usize>, rows: usize, picks: usize, session_selected: Option<usize>) -> Move {
    if rows == 0 {
        return Move::Session;
    }
    match (arrow, selected) {
        (Arrow::Down, Some(i)) if i + 1 < rows => Move::Select(Some(i + 1)),
        (Arrow::Down, Some(_)) if picks > 0 => Move::Select(None),
        (Arrow::Down, Some(_)) => Move::Select(Some(0)),
        (Arrow::Up, Some(i)) if i > 0 => Move::Select(Some(i - 1)),
        (Arrow::Up, Some(_)) if picks > 0 => Move::SessionThen(None),
        (Arrow::Up, Some(_)) => Move::Select(Some(rows - 1)),
        (Arrow::Down, None) if picks == 0 || session_selected == Some(picks - 1) => Move::SessionThen(Some(0)),
        (Arrow::Down, None) => Move::Session,
        (Arrow::Up, None) if picks == 0 || session_selected == Some(0) => Move::Select(Some(rows - 1)),
        (Arrow::Up, None) => Move::Session,
    }
}

/// Whether a component's event still fits the tree on screen: the component is there, of the kind that tells such
/// an event, enabled, and the row and the row button it names are its own. An event queued behind a tree that
/// changed is not handed on when it no longer fits.
pub fn event_fits(tree: &Tree, event: &pui::Event) -> bool {
    match event {
        pui::Event::Clicked { id } => matches!(tree.find(id).map(|n| &n.kind), Some(Kind::Button { enabled: true, .. })),
        pui::Event::Changed { id, .. } | pui::Event::Submitted { id, .. } => matches!(tree.find(id).map(|n| &n.kind), Some(Kind::TextField { .. })),
        pui::Event::RowClicked { list, row } => list_row(tree, list, row).is_some(),
        pui::Event::RowButton { list, row, button } => list_row(tree, list, row).is_some_and(|r| r.buttons.iter().any(|b| &b.id == button)),
        // Drops are numbered by the host and checked when they come in ([`Plugins::panel_event`]).
        pui::Event::Dropped { id, .. } => matches!(tree.find(id).map(|n| &n.kind), Some(Kind::DropZone { .. })),
    }
}

fn list_row<'a>(tree: &'a Tree, list: &str, row: &str) -> Option<&'a pui::ListRow> {
    match tree.find(list).map(|n| &n.kind) {
        Some(Kind::List { rows }) => rows.iter().find(|r| r.id == row),
        _ => None,
    }
}

/// What a queued piece of work belongs to: the session's generation when it was made, and the number of the tree it
/// was made against (the plug-in's thread numbers the session's trees from 1; 0 before the first). Every event, drop,
/// read, decode, write, request and 打开所在文件夹 carries one; before it is handed on or carried out it is checked
/// against the latest generation (and an event against the latest tree), and dropped, with what it held let go, when
/// it no longer belongs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Stamp {
    gen: u64,
    tree: u64,
}

/// Told from the plug-ins' threads after each result, so the window's thread takes it ([`Plugins::poll`]).
type Wake = Arc<dyn Fn() + Send + Sync>;

/// The files of a drop, looked at on the plug-ins' I/O thread, never the window's (a network drive or thousands of
/// files would hold it up): the paths the zone's `accept` does not take by name, those that are gone and folders are
/// left out first, and only then, when the zone takes one file, the first of the rest is kept; at most
/// [`MAX_DROPPED`] files, from the first [`MAX_LOOKED`] paths. Each with its name and size.
fn dropped_files(paths: &[PathBuf], accept: &[String], multiple: bool) -> Vec<Dropped> {
    let mut out = Vec::new();
    for path in paths.iter().take(MAX_LOOKED) {
        if !plugin_panel::takes(accept, path) {
            continue;
        }
        let Ok(meta) = std::fs::metadata(path) else { continue };
        if !meta.is_file() {
            continue;
        }
        let Some(name) = path.file_name().map(|n| n.to_string_lossy().into_owned()) else { continue };
        out.push(Dropped { path: path.clone(), name, size: meta.len() });
        if !multiple || out.len() >= MAX_DROPPED {
            break;
        }
    }
    out
}

/// What the host holds for a plug-in, by kind ([`Books`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Hold {
    /// A file read, from when it is asked for until the session took its bytes; counted by the file's size when it
    /// was dropped.
    Read,
    /// A request's body, from when the session asked until the request is done.
    Send,
    /// A request's answer, from when the request is done until the session took it.
    Receive,
    /// A file to write, from when the session asked until it is written.
    Write,
    /// A picture: being decoded (its bytes and what decoding takes), or decoded and kept.
    Picture,
}

const HOLDS: usize = 5;

/// What one session's [`Books`] count: the pieces and the bytes of each kind.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Counts {
    n: [usize; HOLDS],
    bytes: [u64; HOLDS],
}

impl Counts {
    fn n(&self, kind: Hold) -> usize {
        self.n[kind as usize]
    }

    fn bytes(&self, kind: Hold) -> u64 {
        self.bytes[kind as usize]
    }

    fn total(&self) -> u64 {
        self.bytes.iter().sum()
    }

    /// Whether `bytes` more of `kind` stay within its limits and within [`MAX_HELD`] for the whole plug-in.
    fn fits(&self, kind: Hold, bytes: u64) -> bool {
        if self.total() + bytes > MAX_HELD {
            return false;
        }
        let b = self.bytes(kind) + bytes;
        match kind {
            Hold::Read => self.n(Hold::Read) < MAX_READS && b <= MAX_READING,
            // A request's place is held until the session took its answer.
            Hold::Send => self.n(Hold::Send) + self.n(Hold::Receive) < MAX_REQUESTS && b <= MAX_SENDING,
            Hold::Receive => b <= MAX_RECEIVING,
            Hold::Write => self.n(Hold::Write) < MAX_WRITES && b <= MAX_WRITING,
            Hold::Picture => b <= MAX_PICTURE_BYTES,
        }
    }

    fn add(&mut self, kind: Hold, bytes: u64) {
        self.n[kind as usize] += 1;
        self.bytes[kind as usize] += bytes;
    }

    /// A count that would go below nothing is a fault of the books (the tests catch it); it stops at nothing.
    fn remove(&mut self, kind: Hold, bytes: u64) {
        let k = kind as usize;
        debug_assert!(self.n[k] > 0 && bytes <= self.bytes[k], "a count would go below nothing: {kind:?} {} - {bytes}", self.bytes[k]);
        self.n[k] = self.n[k].saturating_sub(1);
        self.bytes[k] = self.bytes[k].saturating_sub(bytes);
    }
}

/// The books of one session, shared by every thread its data passes through: the plug-in's (which counts what the
/// session asks for before it is handed on), the window's, and the I/O and HTTP threads'. What is counted is held by
/// the data itself ([`Held`]), so the count goes with the data from thread to thread with no moment uncounted, and is
/// let go wherever the data goes: taken by the session, written, decoded into a picture, or dropped (a job not
/// carried out, a result of an ended generation, a call to a plug-in that stopped).
#[derive(Debug, Default)]
struct Books(std::sync::Mutex<Counts>);

impl Books {
    #[cfg(test)]
    fn counts(&self) -> Counts {
        *self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Counts `bytes` of `kind` if they fit; `None` when they do not.
    fn take(self: &Arc<Books>, kind: Hold, bytes: u64) -> Option<Held> {
        let mut c = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if !c.fits(kind, bytes) {
            return None;
        }
        c.add(kind, bytes);
        Some(Held { books: Some(self.clone()), kind, bytes })
    }
}

/// A piece of a session's [`Books`], held by the data it counts: let go when it is dropped.
struct Held {
    books: Option<Arc<Books>>,
    kind: Hold,
    bytes: u64,
}

impl Held {
    /// A request is done: its body's count becomes its answer's, in one step of the books (never a moment with
    /// neither). The answer's `bytes` if they fit what may wait for the session, else none: `false` then, and the
    /// answer is told `too_large` (it still holds its request's place until the session took it).
    fn into_answer(mut self, bytes: u64) -> (Held, bool) {
        let books = self.books.take().expect("a held count has its books");
        let mut c = books.0.lock().unwrap_or_else(|e| e.into_inner());
        c.remove(self.kind, self.bytes);
        let fits = c.fits(Hold::Receive, bytes);
        let kept = if fits { bytes } else { 0 };
        c.add(Hold::Receive, kept);
        drop(c);
        (Held { books: Some(books), kind: Hold::Receive, bytes: kept }, fits)
    }

    /// Holds `bytes` from now, no more than before: a decode's count becomes the picture it gave.
    fn shrink(&mut self, bytes: u64) {
        let Some(books) = self.books.as_ref() else { return };
        let bytes = bytes.min(self.bytes);
        let mut c = books.0.lock().unwrap_or_else(|e| e.into_inner());
        c.bytes[self.kind as usize] -= self.bytes - bytes;
        self.bytes = bytes;
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        if let Some(books) = self.books.take() {
            books.0.lock().unwrap_or_else(|e| e.into_inner()).remove(self.kind, self.bytes);
        }
    }
}

impl std::fmt::Debug for Held {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Held({:?}, {})", self.kind, self.bytes)
    }
}

/// What the window hands the plug-in's thread, in order. A component's event and a drop carry the number of the tree
/// on screen when they were made; a read's and a request's answer carry their count, let go once the session took
/// them.
#[derive(Debug)]
enum Call {
    Input(String),
    Event { event: pui::Event, tree: u64 },
    Drop { zone: String, files: Vec<Dropped>, tree: u64 },
    FileRead { request: RequestId, outcome: FileOutcome, bytes: Vec<u8>, held: Option<Held> },
    Written { request: RequestId, outcome: Result<PathBuf, WriteOutcome> },
    Http { request: RequestId, outcome: HttpOutcome, body: Vec<u8>, held: Option<Held> },
    Close,
}

/// An action of the session's as the window's thread takes it: what the session alone knows (a dropped file's path,
/// a picture's bytes) put in, and counted, on the plug-in's thread before it is handed on. One past the limits holds
/// no data on its way: its bytes are let go there, and the window answers it at once.
enum Step {
    /// The tree, its number, and the dropped files its pictures name.
    Ui { tree: Tree, number: u64, files: Vec<(FileId, PathBuf, u64)> },
    /// A file to read with its count (`size` is what it was dropped with), or the answer it gets at once.
    Read { request: RequestId, path: PathBuf, size: u64, held: Result<Held, FileOutcome> },
    /// A file to write with its bytes and their count, or `None`: answered `failed` at once.
    Write { request: RequestId, name: String, write: Option<(Vec<u8>, Held)>, beside: Option<PathBuf> },
    /// A request with its body's count, or `None`: answered `unreachable` at once.
    Http { request: RequestId, job: Option<(HttpJob, Held)> },
    /// A picture sent, counted by its bytes and what its header says decoding takes (width × height × 4).
    Picture { picture: PictureId, bytes: Vec<u8>, held: Held },
    Reveal { path: PathBuf },
    Notify { text: String, level: Level },
    Close,
}

/// The latest tree the session gave, and its number.
#[derive(Default)]
struct Latest {
    number: u64,
    tree: Option<Tree>,
}

/// The session's actions with what the window needs put in, each piece of data counted in `books` before it leaves
/// the plug-in's thread. A tree is numbered and kept as the latest; a picture sent more than once in one batch goes
/// once, with its last bytes (the session keeps only those), so one decode is started for it, not one per copy.
fn steps(running: &dyn Running, actions: Vec<Action>, latest: &mut Latest, books: &Arc<Books>, id: &str) -> Vec<Step> {
    let mut pictures: Vec<PictureId> = Vec::new();
    actions
        .into_iter()
        .filter_map(|a| match a {
            Action::Ui(tree) => {
                let mut files = Vec::new();
                collect_pictures(&tree.root, &mut |k| {
                    if let pui::Picture::File { file } = k {
                        if !files.iter().any(|(f, _, _)| *f == file) {
                            if let Some(d) = running.file(file) {
                                files.push((file, d.path, d.size));
                            }
                        }
                    }
                });
                latest.number += 1;
                latest.tree = Some(tree.clone());
                Some(Step::Ui { tree, number: latest.number, files })
            }
            Action::Read { request, file, path } => {
                let size = running.file(file).map_or(0, |d| d.size);
                let held = if size > MAX_PAYLOAD as u64 {
                    Err(FileOutcome::TooLarge { size })
                } else {
                    books.take(Hold::Read, size).ok_or_else(|| {
                        log(&format!("plugin {id}: a read past the host's limit of reads on their way; answered failed"));
                        FileOutcome::Failed
                    })
                };
                Some(Step::Read { request, path, size, held })
            }
            Action::Write { request, name, bytes, beside } => {
                let write = books.take(Hold::Write, bytes.len() as u64).map(|h| (bytes, h));
                if write.is_none() {
                    log(&format!("plugin {id}: a write past the host's limit of writes on their way; answered failed"));
                }
                Some(Step::Write { request, name, write, beside })
            }
            Action::Http { request, method, target, headers, body, .. } => {
                let job = books.take(Hold::Send, body.len() as u64).map(|h| (HttpJob { method, target, headers, body }, h));
                if job.is_none() {
                    log(&format!("plugin {id}: a request past the host's limit of requests on their way; answered unreachable"));
                }
                Some(Step::Http { request, job })
            }
            Action::Picture(picture) if pictures.contains(&picture) => None,
            Action::Picture(picture) => {
                pictures.push(picture);
                let bytes = running.picture(picture)?;
                // Only the header is read here; bytes that are no picture of the kinds it may send are not shown.
                let Some((w, h)) = Picture::sent_size(&bytes) else {
                    log(&format!("plugin {id}: picture {} is not a picture it may send; not shown", picture.0));
                    return None;
                };
                let decode = u64::from(w) * u64::from(h) * 4;
                let held = (decode <= MAX_SENT_DECODE).then(|| books.take(Hold::Picture, bytes.len() as u64 + decode)).flatten();
                match held {
                    Some(held) => Some(Step::Picture { picture, bytes, held }),
                    None => {
                        log(&format!("plugin {id}: picture {} is past the host's limit for pictures; not shown", picture.0));
                        None
                    }
                }
            }
            Action::Reveal { path } => Some(Step::Reveal { path }),
            Action::Notify { text, level } => Some(Step::Notify { text, level }),
            Action::Close => Some(Step::Close),
        })
        .collect()
}

/// What comes back to the window's thread.
enum Back {
    Io(Done),
    /// From a plug-in's thread: `calls` of the window's calls answered (its start counts as one), and what came of
    /// it.
    Plugin { gen: u64, calls: usize, result: Result<Vec<Step>, Fault> },
    /// The plug-ins read again by rescan number `scan`, with their rows' icons decoded.
    Scanned { scan: u64, runtime: Box<dyn Runtime>, icons: HashMap<String, Option<Picture>> },
}

/// The rows' icons, decoded once: a plug-in's icon is a small PNG beside its manifest.
fn icons_of(runtime: &dyn Runtime) -> HashMap<String, Option<Picture>> {
    runtime.plugins().iter().map(|p| (p.id.clone(), runtime.icon(&p.id).and_then(|bytes| Picture::from_sent(&bytes)))).collect()
}

/// Counts the plug-in threads alive, for the tests' check that a stopped plug-in's thread ends.
struct Alive(Arc<AtomicUsize>);

impl Drop for Alive {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

/// What a loop of the plug-ins' did with one turn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Turn {
    Did,
    /// Nothing waits for it (only when it does not wait for work).
    Idle,
    Ended,
}

/// Where the plug-ins' loops run (a plug-in's own, the I/O and HTTP threads', a rescan, a close's grace): each on a
/// thread of its own in the program; in the property test, as turns the test takes in an order of its own, so the
/// interleavings of events, trees, stops and answers can be tried one by one.
#[derive(Clone, Default)]
enum Runner {
    #[default]
    Threads,
    #[cfg(test)]
    Steps(Rc<RefCell<Vec<Task>>>),
}

/// One of the property test's loops, given turns by the test.
#[cfg(test)]
type Task = Box<dyn FnMut() -> Turn>;

impl Runner {
    /// Runs `turn` until it ends: on a thread named `name`, waiting for work (`turn(true)`), or as one of the test's
    /// loops (`turn(false)`). `false` when the thread could not start.
    fn run(&self, name: String, mut turn: impl FnMut(bool) -> Turn + Send + 'static) -> bool {
        match self {
            Runner::Threads => match std::thread::Builder::new().name(name.clone()).spawn(move || while turn(true) != Turn::Ended {}) {
                Ok(_) => true,
                Err(e) => {
                    log(&format!("plugins: the thread {name} could not start ({e})"));
                    false
                }
            },
            #[cfg(test)]
            Runner::Steps(tasks) => {
                tasks.borrow_mut().push(Box::new(move || turn(false)));
                true
            }
        }
    }
}

/// A plug-in's own loop, on its own thread: starts the plug-in, then hands its session the window's calls in order
/// and sends back what each gave. A newer input replaces one still waiting. A component's event or a drop is checked
/// against the latest tree the session gave before it is handed on, whatever tree the window showed when it was
/// made: one that no longer fits (the button it names was disabled since, the row went) is dropped, so the session
/// never gets an event of a tree it has replaced. When the loop ends (a `Close`, the plug-in's own close, a fault,
/// the window gone), its generation stops being the live one at once, before the window hears of it, so nothing
/// queued for the session is carried out after; the session (the module and its memory) goes with the loop, and so
/// do the calls still waiting for it, with what they held. What the session asks for is counted in its `books` here,
/// before it is handed on.
struct PluginLoop {
    gen: u64,
    id: String,
    books: Arc<Books>,
    opener: Option<Opener>,
    stop: Stop,
    calls: mpsc::Receiver<Call>,
    back: mpsc::Sender<Back>,
    wake: Wake,
    live: Arc<AtomicU64>,
    running: Option<Box<dyn Running>>,
    latest: Latest,
    waiting: VecDeque<Call>,
    ended: bool,
    _alive: Alive,
}

impl PluginLoop {
    fn turn(&mut self, block: bool) -> Turn {
        if self.ended {
            self.let_go();
            return Turn::Ended;
        }
        if let Some(opener) = self.opener.take() {
            // Closed before it started: it is not started at all.
            if self.live.load(Ordering::Acquire) != self.gen {
                return self.finish();
            }
            return match opener(self.stop.clone()) {
                Ok((running, actions)) => {
                    let s = steps(&*running, actions, &mut self.latest, &self.books, &self.id);
                    let ends = s.iter().any(|s| matches!(s, Step::Close));
                    self.running = Some(running);
                    self.answer(1, Ok(s), ends)
                }
                Err(fault) => self.answer(1, Err(fault), true),
            };
        }
        if self.waiting.is_empty() {
            let got = if block {
                self.calls.recv().ok()
            } else {
                match self.calls.try_recv() {
                    Ok(c) => Some(c),
                    Err(mpsc::TryRecvError::Empty) => return Turn::Idle,
                    Err(mpsc::TryRecvError::Disconnected) => None,
                }
            };
            match got {
                Some(c) => self.waiting.push_back(c),
                None => return self.finish(),
            }
        }
        self.waiting.extend(self.calls.try_iter());
        let Some(mut call) = self.waiting.pop_front() else { return Turn::Idle };
        let mut n = 1;
        while matches!(call, Call::Input(_)) && matches!(self.waiting.front(), Some(Call::Input(_))) {
            call = self.waiting.pop_front().expect("an input waits");
            n += 1;
        }
        let Some(running) = self.running.as_mut() else { return self.finish() };
        let closing = matches!(call, Call::Close);
        // Stopped before its `Close` began (the store withdrew it during the close's grace): the close is not begun.
        if closing && self.stop.is_stopped() {
            log(&format!("plugin {}: stopped before its close began; not told", self.id));
            return self.finish();
        }
        // The window let go of this generation (closed the panel, the plug-in was removed or stopped): nothing but
        // the `Close` it sent is handed to the session any more, and nothing is told back; what the call held goes.
        if !closing && self.live.load(Ordering::Acquire) != self.gen {
            return Turn::Did;
        }
        // An answer's count is let go as soon as the session took it, before what it asks for in return is counted.
        let mut taken: Option<Held> = None;
        let result = match call {
            Call::Input(text) => running.input(&text),
            Call::Event { event, tree } => {
                if fits_latest(&self.latest, &event) {
                    running.event(event)
                } else {
                    log(&format!("plugin: an event made on tree {tree} no longer fits tree {}; not handed on", self.latest.number));
                    Ok(Vec::new())
                }
            }
            Call::Drop { zone, files, tree } => {
                if fits_latest(&self.latest, &pui::Event::Dropped { id: zone.clone(), files: Vec::new() }) {
                    running.drop_files(&zone, files)
                } else {
                    log(&format!("plugin: a drop made on tree {tree} no longer fits tree {}; not handed on", self.latest.number));
                    Ok(Vec::new())
                }
            }
            Call::FileRead { request, outcome, bytes, held } => {
                taken = held;
                running.file_read(request, outcome, bytes)
            }
            Call::Written { request, outcome } => running.written(request, outcome),
            Call::Http { request, outcome, body, held } => {
                taken = held;
                running.http(request, outcome, body)
            }
            Call::Close => running.close(),
        };
        drop(taken);
        match result {
            Ok(actions) => {
                let s = steps(&**running, actions, &mut self.latest, &self.books, &self.id);
                let ends = closing || s.iter().any(|s| matches!(s, Step::Close));
                self.answer(n, Ok(s), ends)
            }
            Err(fault) => self.answer(n, Err(fault), true),
        }
    }

    /// Tells the window what came of `calls` calls. When the plug-in ends with them, its generation stops being the
    /// live one first.
    fn answer(&mut self, calls: usize, result: Result<Vec<Step>, Fault>, ends: bool) -> Turn {
        if ends {
            self.end_generation();
        }
        if self.back.send(Back::Plugin { gen: self.gen, calls, result }).is_ok() {
            (self.wake)();
        }
        if ends {
            self.ended = true;
            self.running = None;
            self.let_go();
            return Turn::Ended;
        }
        Turn::Did
    }

    /// The window let go of the plug-in: the loop ends with nothing more to tell.
    fn finish(&mut self) -> Turn {
        self.end_generation();
        self.ended = true;
        self.running = None;
        self.let_go();
        Turn::Ended
    }

    /// The loop ended: the calls waiting for the session go, and what they held with them.
    fn let_go(&mut self) {
        self.waiting.clear();
        self.calls.try_iter().for_each(drop);
    }

    fn end_generation(&self) {
        let _ = self.live.compare_exchange(self.gen, 0, Ordering::AcqRel, Ordering::Acquire);
    }
}

/// Whether an event still fits the latest tree the session gave (none before its first).
fn fits_latest(latest: &Latest, event: &pui::Event) -> bool {
    latest.tree.as_ref().is_some_and(|t| event_fits(t, event))
}

/// Work for the plug-ins' I/O and HTTP threads, so that no file is looked at, read, written or decoded, and nothing is
/// sent, on the window's thread; with the stamp of the session and tree it was made for. A job holds its count in the
/// session's books ([`Held`]) and hands it on with its result: a job not carried out lets it go.
struct IoJob {
    stamp: Stamp,
    work: Work,
}

enum Work {
    /// A file read for the plug-in; `budget` is the size it was dropped with, the most read.
    Read { request: RequestId, path: PathBuf, budget: u64, held: Held },
    /// A dropped file decoded for the tree's `picture` components and row icons.
    File { file: FileId, path: PathBuf, held: Held },
    /// A picture the plug-in sent, decoded; `job` numbers the decode, so an older one's result is told from a newer.
    Sent { job: u64, picture: PictureId, bytes: Vec<u8>, held: Held },
    /// A file the plug-in wrote: its count goes once it is written.
    Write { request: RequestId, name: String, bytes: Vec<u8>, beside: Option<PathBuf>, held: Held },
    /// 打开所在文件夹 for a file the plug-in wrote.
    Reveal { path: PathBuf },
    /// A plug-in's HTTP request, on the HTTP thread, holding its body's count until the answer's takes its place.
    Http { request: RequestId, job: HttpJob, held: Held },
    /// The paths of a drop on zone `zone`, to be looked at and filtered ([`dropped_files`]).
    Drop { zone: String, paths: Vec<PathBuf>, accept: Vec<String>, multiple: bool },
}

/// A job done, or not carried out (`Skipped`: its generation was no longer the live one, or it had nothing to tell),
/// back on the window's thread with its stamp.
struct Done {
    stamp: Stamp,
    out: Out,
}

enum Out {
    Read { request: RequestId, outcome: FileOutcome, bytes: Vec<u8>, held: Held },
    /// A picture holds the count of its pixels.
    File { file: FileId, picture: Option<(Picture, Held)> },
    Sent { job: u64, picture: PictureId, decoded: Option<(Picture, Held)> },
    Written { request: RequestId, outcome: Result<PathBuf, WriteOutcome> },
    Http { request: RequestId, outcome: HttpOutcome, body: Vec<u8>, held: Held },
    Dropped { zone: String, files: Vec<Dropped> },
    Skipped,
}

/// The plug-ins' I/O loop (`plugin-io`, holding a COM apartment for Explorer) or HTTP loop (`plugin-http`, so a slow
/// server holds up no read or write): one job a turn, its result to the window and a wake after it. A job whose
/// generation is not the live one is not carried out (nothing is read, written, shown or sent for a session that
/// stopped) and comes back skipped; a request on its way stops at its next round once its generation went.
fn worker(rx: mpsc::Receiver<IoJob>, live: Arc<AtomicU64>, back: mpsc::Sender<Back>, wake: Wake, system: System, com: bool) -> impl FnMut(bool) -> Turn + Send + 'static {
    let mut apartment = None;
    move |block| {
        if block && com && apartment.is_none() {
            apartment = Some(crate::util::Apartment::enter());
        }
        let job = if block {
            match rx.recv() {
                Ok(j) => j,
                Err(_) => return Turn::Ended,
            }
        } else {
            match rx.try_recv() {
                Ok(j) => j,
                Err(mpsc::TryRecvError::Empty) => return Turn::Idle,
                Err(mpsc::TryRecvError::Disconnected) => return Turn::Ended,
            }
        };
        let gen = job.stamp.gen;
        let cancelled = || live.load(Ordering::Acquire) != gen;
        let out = if cancelled() { Out::Skipped } else { work(job.work, &system, &cancelled) };
        if back.send(Back::Io(Done { stamp: job.stamp, out })).is_err() {
            return Turn::Ended;
        }
        wake();
        Turn::Did
    }
}

/// One job, on the plug-ins' I/O or HTTP thread; `cancelled` says the job's generation went.
fn work(work: Work, system: &System, cancelled: &dyn Fn() -> bool) -> Out {
    match work {
        // Counted by the size the file was dropped with, the most it reads, until the session took it.
        Work::Read { request, path, budget, held } => {
            let (outcome, bytes) = read_file(&path, budget);
            Out::Read { request, outcome, bytes, held }
        }
        Work::File { file, path, held } => Out::File { file, picture: decoded(decode_file(&path), held) },
        Work::Sent { job, picture, bytes, held } => {
            let p = Picture::from_sent(&bytes);
            drop(bytes);
            Out::Sent { job, picture, decoded: decoded(p, held) }
        }
        Work::Write { request, name, bytes, beside, held } => {
            let outcome = write_out(&name, &bytes, beside.as_deref(), || (system.downloads)());
            drop((bytes, held));
            if let Err(e) = &outcome {
                log(&format!("plugins: {name:?} was not written ({e:?})"));
            }
            Out::Written { request, outcome }
        }
        Work::Reveal { path } => {
            (system.reveal)(&path);
            Out::Skipped
        }
        // The body's count becomes the answer's here, as the answer comes, with no moment between: an answer past
        // what may wait for the session is told `too_large`, and its body is let go here. Stopped on its way: told
        // as unreachable, which the window drops as its generation went.
        Work::Http { request, job, held } => {
            let (outcome, body) = (system.http)(&job, cancelled).unwrap_or((HttpOutcome::Unreachable, Vec::new()));
            drop(job);
            let (held, fits) = held.into_answer(body.len() as u64);
            if fits {
                Out::Http { request, outcome, body, held }
            } else {
                log("plugins: an answer past the host's limit of answers waiting for a plug-in; answered too_large");
                Out::Http { request, outcome: HttpOutcome::TooLarge, body: Vec::new(), held }
            }
        }
        Work::Drop { zone, paths, accept, multiple } => Out::Dropped { zone, files: dropped_files(&paths, &accept, multiple) },
    }
}

/// A decoded picture with its count, which holds its pixels from now (no more than it held to decode it); nothing
/// held for no picture.
fn decoded(picture: Option<Picture>, mut held: Held) -> Option<(Picture, Held)> {
    let p = picture?;
    held.shrink(picture_bytes(&p));
    Some((p, held))
}

/// A file read for the plug-in: no more than `budget` bytes (its size when it was dropped, which the read was
/// counted by). A file that grew past that since is `failed`, one that went is `missing`.
fn read_file(path: &Path, budget: u64) -> (FileOutcome, Vec<u8>) {
    use std::io::Read;
    let file = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (FileOutcome::Missing, Vec::new()),
        Err(_) => return (FileOutcome::Failed, Vec::new()),
    };
    match file.metadata() {
        Ok(m) if !m.is_file() => return (FileOutcome::Missing, Vec::new()),
        Ok(m) if m.len() > MAX_PAYLOAD as u64 => return (FileOutcome::TooLarge { size: m.len() }, Vec::new()),
        Ok(m) if m.len() > budget => return (FileOutcome::Failed, Vec::new()),
        Ok(_) => {}
        Err(_) => return (FileOutcome::Failed, Vec::new()),
    }
    let mut bytes = Vec::new();
    match file.take(budget.saturating_add(1)).read_to_end(&mut bytes) {
        Ok(_) if bytes.len() as u64 <= budget => (FileOutcome::Data { size: bytes.len() as u64 }, bytes),
        _ => (FileOutcome::Failed, Vec::new()),
    }
}

/// The most names a write tries (`name`, `name (1)`... `name (999)`) before it is answered `failed`.
const MAX_NAMES: u32 = 1000;
/// The mark of the web a written file carries: Windows treats it as downloaded from the internet (SmartScreen,
/// Office's protected view), whatever its extension.
const ZONE_MARK: &str = "[ZoneTransfer]\r\nZoneId=3\r\n";

/// Writes a plug-in's file: into the folder of `beside` (a file the person dropped) or else of `downloads`, under
/// `name` (already checked by the protocol: a plain name, no folder, no device name, no blocked extension), or
/// `name (1)`, `name (2)`... when that is taken: a file is only ever created, never opened over one that is there, so
/// neither the dropped file nor any other is overwritten. The file gets the mark of the web; one that cannot carry
/// it is removed and the write fails. The path as written, or `failed`.
pub fn write_out(name: &str, bytes: &[u8], beside: Option<&Path>, downloads: impl FnOnce() -> Option<PathBuf>) -> Result<PathBuf, WriteOutcome> {
    use std::io::Write;
    let folder = match beside {
        Some(b) => b.parent().map(Path::to_path_buf),
        None => downloads(),
    }
    .ok_or(WriteOutcome::Failed)?;
    // `a (compressed).png` → `a (compressed) (1).png`; a name without an extension takes the number at its end.
    let (stem, ext) = match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => (stem, Some(ext)),
        _ => (name, None),
    };
    for n in 0..MAX_NAMES {
        let candidate = match (n, ext) {
            (0, _) => name.to_string(),
            (n, Some(ext)) => format!("{stem} ({n}).{ext}"),
            (n, None) => format!("{stem} ({n})"),
        };
        let path = folder.join(candidate);
        if std::fs::symlink_metadata(&path).is_ok() {
            continue;
        }
        let mut file = match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(_) => return Err(WriteOutcome::Failed),
        };
        let wrote = file.write_all(bytes).and_then(|_| file.flush());
        drop(file);
        if wrote.is_err() || mark_of_the_web(&path).is_err() {
            let _ = std::fs::remove_file(&path);
            return Err(WriteOutcome::Failed);
        }
        return Ok(path);
    }
    Err(WriteOutcome::Failed)
}

/// The `Zone.Identifier` stream beside the file's data.
fn mark_of_the_web(path: &Path) -> std::io::Result<()> {
    let mut stream = path.as_os_str().to_owned();
    stream.push(":Zone.Identifier");
    std::fs::write(PathBuf::from(stream), ZONE_MARK)
}

/// The bytes a decoded picture holds.
fn picture_bytes(p: &Picture) -> u64 {
    let (w, h) = p.size();
    u64::from(w) * u64::from(h) * 4
}

/// The open plug-in, as the window's thread knows it.
struct Open {
    /// This session's generation: the jobs it started and its plug-in's answers carry it, and a result of another is
    /// dropped.
    gen: u64,
    index: usize,
    /// The plug-in's thread, while it runs; `None` once it stopped and the panel stays to say so.
    calls: Option<mpsc::Sender<Call>>,
    stop: Stop,
    /// What the host holds for the session, shared with its plug-in's thread and the jobs it started.
    books: Arc<Books>,
    /// Calls handed to the plug-in's thread (its start among them) and not answered yet: while any is, the plug-in
    /// is at work.
    busy: usize,
    tree: Option<Rc<Tree>>,
    /// The number of the tree on screen.
    tree_number: u64,
    /// The dropped files the trees named as pictures, by the numbers the session gave them, with their sizes then.
    files: HashMap<FileId, (PathBuf, u64)>,
    /// The pictures the plug-in sent, decoded, each holding its count; `fresh` while no tree came since it arrived (a
    /// picture may come before the tree that shows it).
    sent: HashMap<PictureId, (Picture, bool, Held)>,
    /// The newest decode job of each sent picture on its way: an older one's result is dropped when it comes.
    newest: HashMap<PictureId, u64>,
    next_job: u64,
    /// The dropped files the tree shows as pictures, decoded, each holding its count (`None`: not a picture, or too
    /// large).
    decoded: HashMap<FileId, Option<(Picture, Held)>>,
    /// The dropped files being decoded.
    decoding: Vec<FileId>,
    notice: Option<Notice>,
}

impl Open {
    /// The pictures the tree no longer shows are let go at once, and their counts with them; a sent picture that came
    /// after the last tree stays for the tree that will show it.
    fn let_go(&mut self, tree: &Tree) {
        let mut named = Vec::new();
        collect_pictures(&tree.root, &mut |k| named.push(k));
        self.decoded.retain(|file, _| named.contains(&pui::Picture::File { file: *file }));
        self.sent.retain(|picture, (_, fresh, _)| {
            let keep = *fresh || named.contains(&pui::Picture::Sent { picture: *picture });
            *fresh = false;
            keep
        });
    }

    /// The session's generation ended with the panel staying (out of time, stopped): nothing on its way for it will
    /// be carried out or taken. What it held goes with it: jobs not carried out, results of a generation gone and
    /// calls to a plug-in that stopped are dropped, and their counts with them. The pictures drawn stay with the
    /// tree.
    fn halt(&mut self) {
        self.calls = None;
        self.busy = 0;
        self.newest.clear();
        self.decoding.clear();
    }

    /// The tests' look at the books: within every limit, and the pictures counted at least as the pictures kept.
    #[cfg(test)]
    fn books(&self) -> Result<(), String> {
        let c = self.books.counts();
        let limits = [
            (Hold::Read, MAX_READING),
            (Hold::Send, MAX_SENDING),
            (Hold::Receive, MAX_RECEIVING),
            (Hold::Write, MAX_WRITING),
            (Hold::Picture, MAX_PICTURE_BYTES),
        ];
        for (kind, max) in limits {
            if c.bytes(kind) > max {
                return Err(format!("{kind:?}: {} counted, past {max}", c.bytes(kind)));
            }
        }
        if c.n(Hold::Read) > MAX_READS || c.n(Hold::Send) + c.n(Hold::Receive) > MAX_REQUESTS || c.n(Hold::Write) > MAX_WRITES {
            return Err(format!("too many on their way: {c:?}"));
        }
        if c.total() > MAX_HELD {
            return Err(format!("{} held, past {MAX_HELD}", c.total()));
        }
        if c.bytes(Hold::Picture) < self.kept() {
            return Err(format!("pictures: {} counted, {} kept", c.bytes(Hold::Picture), self.kept()));
        }
        Ok(())
    }

    /// The bytes of the pictures kept.
    #[cfg(test)]
    fn kept(&self) -> u64 {
        self.decoded.values().flatten().map(|(p, _)| picture_bytes(p)).sum::<u64>() + self.sent.values().map(|(p, _, _)| picture_bytes(p)).sum::<u64>()
    }

    /// The tests' look once nothing is on its way: no read, request, answer, write or decode is still counted, and
    /// the pictures are counted by the pictures kept.
    #[cfg(test)]
    fn settled(&self) -> Result<(), String> {
        self.books()?;
        let c = self.books.counts();
        let others = [Hold::Read, Hold::Send, Hold::Receive, Hold::Write];
        if others.iter().any(|k| c.n(*k) > 0) || c.bytes(Hold::Picture) != self.kept() || !self.decoding.is_empty() {
            return Err(format!("still counted with nothing on its way: {c:?}, {} kept, file decodes {:?}", self.kept(), self.decoding));
        }
        Ok(())
    }

    /// The bytes the host holds for the plug-in. Never past [`MAX_HELD`].
    #[cfg(test)]
    fn held(&self) -> u64 {
        self.books.counts().total()
    }

    /// The bytes counted of `kind`.
    #[cfg(test)]
    fn count(&self, kind: Hold) -> u64 {
        self.books.counts().bytes(kind)
    }

    /// The pieces counted of `kind`.
    #[cfg(test)]
    fn pieces(&self, kind: Hold) -> usize {
        self.books.counts().n(kind)
    }
}

/// What a step of the plug-in's did to the panel.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    /// The panel closed (the plug-in closed itself, or was stopped).
    pub closed: bool,
    /// The installed plug-ins were read again: the rows for the typed text may be others.
    pub rows_changed: bool,
}

/// How the plug-ins are read: the data folder's `plugins/` and `disabled.txt` (in the test builds with the mock after
/// them). Called once at the start and again, on a thread of its own, for each [`Plugins::rescan`].
pub type Scan = Arc<dyn Fn() -> Box<dyn Runtime> + Send + Sync>;

pub struct Plugins {
    runtime: Box<dyn Runtime>,
    /// How to read the plug-ins again; `None` for a fixed list (the tests).
    scan: Option<Scan>,
    /// Rescans started; a rescan's result is taken only if no later one was started.
    scans: u64,
    /// The plug-ins the store is changing or has changed on disk ([`Plugins::withdraw`]), each with the last rescan
    /// started before: their rows are not shown and cannot be opened until a list read after that comes.
    withheld: Vec<(String, u64)>,
    /// The plug-ins told `Close` whose grace has not run out ([`Plugins::close`]), by id, with their `Stop`: a
    /// withdraw stops them at once.
    closing: Vec<(String, Stop)>,
    open: Option<Open>,
    /// Among the plug-in rows shown for the typed text, the selected one; `None` while the session's own selection
    /// shows.
    selected: Option<usize>,
    icons: HashMap<String, Option<Picture>>,
    wake: Wake,
    system: System,
    runner: Runner,
    /// What the threads send back, and the end they send it on.
    results: mpsc::Receiver<Back>,
    results_to: mpsc::Sender<Back>,
    /// The I/O loop's and the HTTP loop's jobs, each loop started with its first job.
    worker: Option<mpsc::Sender<IoJob>>,
    http: Option<mpsc::Sender<IoJob>>,
    /// The live generation (the open session's while its plug-in runs; 0 when none), shared with the plug-in's
    /// thread and the I/O and HTTP threads. The window sets it when a session opens and clears it when the panel
    /// closes or the plug-in stops; the plug-in's thread clears it when its session ends.
    live: Arc<AtomicU64>,
    /// Generations given out.
    gens: u64,
    /// I/O jobs sent and not come back.
    pending: usize,
    /// The plug-in threads alive.
    alive: Arc<AtomicUsize>,
}

impl Plugins {
    /// A fixed list (the tests). `wake` is called on the plug-ins' threads whenever a result waits for
    /// [`Plugins::poll`].
    #[cfg(test)]
    pub fn new(runtime: Box<dyn Runtime>, wake: Wake) -> Plugins {
        Plugins::with_system(runtime, wake, System::real())
    }

    /// The plug-ins `scan` reads, now (at the start, on the window's thread) and again for each [`Plugins::rescan`].
    pub fn scanned(scan: Scan, wake: Wake) -> Plugins {
        Plugins::scanned_with(scan, wake, System::real())
    }

    pub fn scanned_with(scan: Scan, wake: Wake, system: System) -> Plugins {
        let mut p = Plugins::with_system(scan(), wake, system);
        p.scan = Some(scan);
        p
    }

    pub fn with_system(runtime: Box<dyn Runtime>, wake: Wake, system: System) -> Plugins {
        let icons = icons_of(&*runtime);
        let (results_to, results) = mpsc::channel();
        Plugins {
            runtime,
            scan: None,
            scans: 0,
            withheld: Vec::new(),
            closing: Vec::new(),
            open: None,
            selected: None,
            icons,
            wake,
            system,
            runner: Runner::Threads,
            results,
            results_to,
            worker: None,
            http: None,
            live: Arc::new(AtomicU64::new(0)),
            gens: 0,
            pending: 0,
            alive: Arc::new(AtomicUsize::new(0)),
        }
    }

    /// The property test's: every loop is a turn the test takes.
    #[cfg(test)]
    fn stepped(runtime: Box<dyn Runtime>, system: System, scan: Option<Scan>) -> (Plugins, Rc<RefCell<Vec<Task>>>) {
        let tasks: Rc<RefCell<Vec<Task>>> = Rc::default();
        let mut p = Plugins::with_system(runtime, Arc::new(|| {}), system);
        p.runner = Runner::Steps(tasks.clone());
        p.scan = scan;
        (p, tasks)
    }

    pub fn is_open(&self) -> bool {
        self.open.is_some()
    }

    /// Closing a panel may leave its thread or I/O running beyond the last visible frame.
    pub(super) fn busy(&self) -> bool {
        self.is_open() || self.pending != 0 || self.alive.load(Ordering::Acquire) != 0
            || LIVE.with(|live| live.try_borrow().map_or(true, |state| state.as_ref().is_some_and(|s| s.job.is_some())))
    }

    /// The open plug-in's manifest.
    pub fn open_plugin(&self) -> Option<&Plugin> {
        self.open.as_ref().and_then(|o| self.runtime.plugins().get(o.index))
    }

    fn open_id_or_empty(&self) -> String {
        self.open_plugin().map(|p| p.id.clone()).unwrap_or_default()
    }

    /// The plug-in rows for the typed text while no panel is open, less the plug-ins withheld.
    pub fn matches(&self, text: &str) -> Vec<Match> {
        if self.open.is_some() {
            return Vec::new();
        }
        let plugins = self.runtime.plugins();
        matches(plugins, text).into_iter().filter(|m| plugins.get(m.index).is_some_and(|p| !self.is_withheld(&p.id))).collect()
    }

    fn is_withheld(&self, id: &str) -> bool {
        self.withheld.iter().any(|(w, _)| w == id)
    }

    /// The store is about to change plug-in `id` on disk (install or update it, remove it, switch it off); called on
    /// the window's thread before the change. Its open panel, if it has one, goes now and the plug-in is stopped at
    /// once (`Stop`): its generation ends, so what is queued for it and an opener still on its way are dropped, and
    /// the old module does not run on while its files are replaced. Its rows are withheld from the list as it was
    /// read (not shown, not opened) until a list read after this comes ([`Plugins::rescan`], which the store asks for
    /// once its step is done): the manifest of the old list never goes with a module of the new.
    pub fn withdraw(&mut self, id: &str) -> Outcome {
        let at = self.scans;
        match self.withheld.iter_mut().find(|(w, _)| w == id) {
            Some(w) => w.1 = at,
            None => self.withheld.push((id.to_string(), at)),
        }
        self.selected = None;
        // Closed a moment ago and still in its close's grace: stopped now, before the store changes its files, and a
        // `Close` not yet begun is not begun.
        self.closing.retain(|(w, stop)| {
            if w == id {
                if !stop.is_stopped() {
                    log(&format!("plugin {id}: the store changes it during its close's grace; stopped at once"));
                }
                stop.stop();
                return false;
            }
            !stop.is_stopped()
        });
        if self.open_plugin().is_some_and(|p| p.id == id) {
            log(&format!("plugin {id}: the store changes it while its panel is open; the panel closes and it is stopped"));
            self.end();
            return Outcome { closed: true, rows_changed: true };
        }
        Outcome { closed: false, rows_changed: true }
    }

    /// The selected plug-in row.
    pub fn selected(&self) -> Option<usize> {
        self.selected
    }

    pub fn set_selected(&mut self, selected: Option<usize>) {
        self.selected = selected;
    }

    /// The text of the box is now this, typed or put there by the program: an exact match selects its plug-in's
    /// row (the first, as the exact ones come first); anything else leaves the session's selection.
    pub fn text_changed(&mut self, text: &str) {
        self.selected = self.matches(text).first().filter(|m| m.exact).map(|_| 0);
    }

    /// The first `rows` plug-in rows as the window draws them.
    pub fn lines(&self, text: &str, rows: usize) -> Vec<SceneLine> {
        let found = self.matches(text);
        let mut out = Vec::with_capacity(found.len().min(rows));
        for (j, m) in found.into_iter().take(rows).enumerate() {
            let Some(p) = self.runtime.plugins().get(m.index) else { continue };
            let (id, name) = (p.id.clone(), p.name.clone());
            let icon = self.icons.get(&id).cloned().flatten();
            let mut name = Marked::plain(name);
            let mut second = Marked::plain(format!("{ROW_PREFIX}{}", m.keyword));
            if m.on == MatchOn::Name {
                name.marks = m.marks;
            } else {
                let shift = ROW_PREFIX.chars().count() as u32;
                second.marks = m.marks.iter().map(|k| k + shift).collect();
            }
            out.push(SceneLine::Row { selected: self.selected == Some(j), name, second: Some(second), flag: None, icon });
        }
        out
    }

    /// Return the same initial input to the edit box that the plug-in receives.
    pub fn open_row(&mut self, row: usize, text: &str) -> Option<String> {
        let m = self.matches(text).into_iter().nth(row)?;
        let input = if m.pass_rest { rest_of(text) } else { String::new() };
        self.open_index(m.index, &input).then_some(input)
    }

    fn open_index(&mut self, index: usize, rest: &str) -> bool {
        self.close();
        let Some(plugin) = self.runtime.plugins().get(index) else { return false };
        let id = plugin.id.clone();
        if self.is_withheld(&id) {
            log(&format!("plugin {id}: being changed by the store; not opened until the plug-ins are read again"));
            return false;
        }
        let Some(opener) = self.runtime.opener(&id) else {
            log(&format!("plugin {id}: could not be opened"));
            return false;
        };
        self.gens += 1;
        let gen = self.gens;
        let stop = Stop::new();
        let (calls, rx) = mpsc::channel::<Call>();
        let books = Arc::new(Books::default());
        self.alive.fetch_add(1, Ordering::AcqRel);
        let mut plugin_loop = PluginLoop {
            gen,
            id: id.clone(),
            books: books.clone(),
            opener: Some(opener),
            stop: stop.clone(),
            calls: rx,
            back: self.results_to.clone(),
            wake: self.wake.clone(),
            live: self.live.clone(),
            running: None,
            latest: Latest::default(),
            waiting: VecDeque::new(),
            ended: false,
            _alive: Alive(self.alive.clone()),
        };
        // The generation is live before the loop can end it.
        self.live.store(gen, Ordering::Release);
        if !self.runner.run(format!("plugin {id}"), move |block| plugin_loop.turn(block)) {
            self.live.store(0, Ordering::Release);
            return false;
        }
        log(&format!("plugin {id}: opened"));
        self.open = Some(Open {
            gen,
            index,
            calls: Some(calls),
            stop,
            books,
            busy: 1,
            tree: None,
            tree_number: 0,
            files: HashMap::new(),
            sent: HashMap::new(),
            newest: HashMap::new(),
            next_job: 1,
            decoded: HashMap::new(),
            decoding: Vec::new(),
            notice: None,
        });
        self.selected = None;
        if !rest.is_empty() {
            self.call(Call::Input(rest.to_string()));
        }
        true
    }

    /// A call to the open plug-in's thread. Nothing once the plug-in has stopped.
    fn call(&mut self, call: Call) {
        let Some(open) = self.open.as_mut() else { return };
        let Some(calls) = open.calls.as_ref() else { return };
        if calls.send(call).is_ok() {
            open.busy += 1;
        }
    }

    /// The text of the box while the panel is open: the plug-in's input.
    pub fn input(&mut self, text: &str) -> Outcome {
        self.call(Call::Input(text.to_string()));
        Outcome::default()
    }

    /// What the person did in the panel. Checked against the tree on screen first: an event for a component that
    /// went, changed kind or was disabled, or a drop on a zone that went, is dropped here; the plug-in's thread checks
    /// the event again against the latest tree before the session gets it. The paths of a drop are looked at on the
    /// I/O thread, which hands the files the zone takes to the plug-in's thread.
    pub fn panel_event(&mut self, event: PanelEvent) -> Outcome {
        let Some(open) = self.open.as_ref() else { return Outcome::default() };
        let Some(tree) = open.tree.clone() else { return Outcome::default() };
        let stamp = Stamp { gen: open.gen, tree: open.tree_number };
        let running = open.calls.is_some();
        match event {
            PanelEvent::Component(e) => {
                if !event_fits(&tree, &e) {
                    log(&format!("plugin {}: an event no longer fits the panel; not handed on", self.open_id_or_empty()));
                    return Outcome::default();
                }
                self.call(Call::Event { event: e, tree: stamp.tree });
            }
            PanelEvent::Dropped { id, paths } => {
                let Some(Kind::DropZone { accept, multiple, .. }) = tree.find(&id).map(|n| &n.kind) else { return Outcome::default() };
                if running {
                    let work = Work::Drop { zone: id, paths, accept: accept.clone(), multiple: *multiple };
                    self.submit(IoJob { stamp, work });
                }
            }
        }
        Outcome::default()
    }

    /// The person closes the panel (Esc, the window's hide, Alt+F4, a confirm step): the session's generation ends at
    /// once (nothing queued for it is carried out), a plug-in at work is stopped at once, and an idle one is told
    /// `Close` and stopped if it is not done in [`CLOSE_GRACE`] (at once when the grace's thread cannot start). Its
    /// thread ends within a fuel slice of the stop, and the session goes with it. What the panel held goes now.
    /// Nothing when none is open.
    pub fn close(&mut self) {
        let Some(open) = self.open.take() else { return };
        self.live.store(0, Ordering::Release);
        let id = self.runtime.plugins().get(open.index).map(|p| p.id.clone()).unwrap_or_default();
        match open.calls {
            None => log(&format!("plugin {id}: closed")),
            Some(_) if open.busy > 0 => {
                open.stop.stop();
                log(&format!("plugin {id}: closed while at work; stopped"));
            }
            Some(calls) => {
                if calls.send(Call::Close).is_ok() {
                    self.closing.retain(|(_, stop)| !stop.is_stopped());
                    self.closing.push((id.clone(), open.stop.clone()));
                    let mut grace = Some(open.stop.clone());
                    let started = self.runner.run("plugin close".into(), move |block| {
                        if block {
                            std::thread::sleep(CLOSE_GRACE);
                        }
                        if let Some(stop) = grace.take() {
                            stop.stop();
                        }
                        Turn::Ended
                    });
                    if !started {
                        open.stop.stop();
                        log(&format!("plugin {id}: the grace for its close could not start; stopped at once"));
                    }
                }
                log(&format!("plugin {id}: closed"));
            }
        }
    }

    /// The panel goes without a word to the plug-in: it closed itself or stopped, or was removed; it is stopped.
    fn end(&mut self) {
        if let Some(open) = self.open.take() {
            self.live.store(0, Ordering::Release);
            open.stop.stop();
        }
    }

    /// The installed plug-ins changed (the store installed, removed, switched one off or on): they are read again
    /// (`plugins/` and `disabled.txt`) on a thread of their own, and [`Plugins::poll`] takes the new list with
    /// `rows_changed`. A plug-in removed or switched off whose panel is open has its panel closed and is stopped
    /// then (its generation ends). `false` for a fixed list, or when the thread could not start.
    pub fn rescan(&mut self) -> bool {
        let Some(scan) = self.scan.clone() else { return false };
        self.scans += 1;
        let (number, back, wake) = (self.scans, self.results_to.clone(), self.wake.clone());
        let mut once = Some(scan);
        self.runner.run("plugin scan".into(), move |_| {
            if let Some(scan) = once.take() {
                let runtime = scan();
                let icons = icons_of(&*runtime);
                if back.send(Back::Scanned { scan: number, runtime, icons }).is_ok() {
                    wake();
                }
            }
            Turn::Ended
        })
    }

    /// The plug-ins read again take the old ones' place. The open panel's plug-in, if it is still among them as it
    /// was, keeps its panel and its session's generation (its requests on their way are its session's, which goes
    /// on), whatever keywords the person gave it since; if it was removed, switched off or updated (its manifest is
    /// another), the panel goes, the generation ends and the plug-in is stopped at once: the old module does not run
    /// on, and the next open starts the new one.
    fn replace(&mut self, runtime: Box<dyn Runtime>, icons: HashMap<String, Option<Picture>>) -> Outcome {
        let was = self.open_plugin().cloned();
        let open_id = was.as_ref().map(|p| p.id.clone());
        self.runtime = runtime;
        self.icons = icons;
        self.selected = None;
        log(&format!("plugins: read again; {} installed", self.runtime.plugins().len()));
        let Some(id) = open_id else { return Outcome { closed: false, rows_changed: true } };
        match self.runtime.plugins().iter().position(|p| p.id == id) {
            Some(index) if was.as_ref().is_some_and(|w| !same_installation(w, &self.runtime.plugins()[index])) => {
                log(&format!("plugin {id}: updated while its panel was open; the panel closes and the old one is stopped"));
                self.end();
                Outcome { closed: true, rows_changed: true }
            }
            Some(index) => {
                if let Some(o) = self.open.as_mut() {
                    o.index = index;
                }
                Outcome { closed: false, rows_changed: true }
            }
            None => {
                log(&format!("plugin {id}: removed or switched off while its panel was open; the panel closes and it is stopped"));
                self.end();
                Outcome { closed: true, rows_changed: true }
            }
        }
    }

    /// The panel's picture for the window while one is open: the plug-in's tree, or 正在打开插件… until it comes.
    pub fn panel_scene(&self) -> Option<PanelScene> {
        let open = self.open.as_ref()?;
        let Some(tree) = open.tree.clone() else {
            let text = if open.calls.is_some() { STARTING } else { "" };
            let root = Node { id: "starting".into(), kind: Kind::Text { text: text.into(), style: TextStyle::Hint } };
            return Some(PanelScene { tree: Rc::new(Tree { root }), pictures: Vec::new(), notice: open.notice.clone() });
        };
        let mut pictures = Vec::new();
        collect_pictures(&tree.root, &mut |k| {
            let found = match k {
                pui::Picture::Sent { picture } => open.sent.get(&picture).map(|(p, _, _)| p.clone()),
                pui::Picture::File { file } => open.decoded.get(&file).and_then(|d| d.as_ref()).map(|(p, _)| p.clone()),
            };
            if let Some(p) = found {
                if !pictures.iter().any(|(x, _)| *x == k) {
                    pictures.push((k, p));
                }
            }
        });
        Some(PanelScene { tree, pictures, notice: open.notice.clone() })
    }

    /// The height the open panel asks for under the input row, in logical units.
    pub fn panel_height(&self) -> Option<f32> {
        self.panel_scene().map(|s| plugin_panel::wanted_height(&s))
    }

    /// What the plug-ins' threads sent back: the plug-in's steps carried out, each read and write answered, each
    /// picture kept for the panel. `None` when nothing came back; otherwise what it did to the panel.
    pub fn poll(&mut self) -> Option<Outcome> {
        let mut any = false;
        let mut outcome = Outcome::default();
        while let Ok(back) = self.results.try_recv() {
            any = true;
            let o = self.take(back);
            outcome.closed |= o.closed;
            outcome.rows_changed |= o.rows_changed;
        }
        any.then_some(outcome)
    }

    fn take(&mut self, back: Back) -> Outcome {
        match back {
            Back::Io(done) => self.take_io(done),
            Back::Scanned { scan, runtime, icons } => {
                if scan != self.scans {
                    return Outcome::default();
                }
                // A list read after the store's change: what it withheld before is shown as this list has it.
                self.withheld.retain(|(_, at)| *at >= scan);
                self.replace(runtime, icons)
            }
            Back::Plugin { gen, calls, result } => {
                let Some(o) = self.open.as_mut().filter(|o| o.gen == gen && o.calls.is_some()) else { return Outcome::default() };
                o.busy = o.busy.saturating_sub(calls);
                match result {
                    Ok(steps) => {
                        for step in steps {
                            if self.act(step).closed {
                                return Outcome { closed: true, ..Outcome::default() };
                            }
                        }
                        // The answers the session took let their counts go: dropped files waiting to be decoded may
                        // start now.
                        self.want_pictures();
                        Outcome::default()
                    }
                    Err(fault) => self.fault(fault),
                }
            }
        }
    }

    /// The plug-in stopped, and its generation with it. Out of time, the panel stays to say so (and so does a stop
    /// the program made while the panel stayed), and what was on its way for it is let go; any other fault closes it.
    fn fault(&mut self, fault: Fault) -> Outcome {
        let id = self.open_id_or_empty();
        let text = match fault {
            Fault::Trap(Trap::Time) => TIMED_OUT,
            Fault::Trap(Trap::Cancelled) => CANCELLED,
            other => {
                log(&format!("plugin {id}: stopped; {other:?}"));
                self.end();
                return Outcome { closed: true, ..Outcome::default() };
            }
        };
        log(&format!("plugin {id}: stopped; {fault:?}"));
        self.live.store(0, Ordering::Release);
        if let Some(o) = self.open.as_mut() {
            o.halt();
            o.notice = Some(Notice { text: text.into(), level: Level::Error });
        }
        Outcome::default()
    }

    /// One result of the I/O or HTTP thread. A result of a generation that is not the open session's live one is
    /// dropped, and what it held with it. Whatever came back may have let counts go (a file written, an answer
    /// smaller than its request's body, a picture decoded or dropped): the dropped files waiting to be decoded are
    /// looked at again after it.
    fn take_io(&mut self, done: Done) -> Outcome {
        self.pending = self.pending.saturating_sub(1);
        let Done { stamp, out } = done;
        if matches!(out, Out::Skipped) {
            return Outcome::default();
        }
        let id = self.open_id_or_empty();
        let Some(o) = self.open.as_mut().filter(|o| o.gen == stamp.gen && o.calls.is_some()) else { return Outcome::default() };
        match out {
            Out::Skipped => {}
            // The answers hold their counts until the session took them.
            Out::Read { request, outcome, bytes, held } => self.call(Call::FileRead { request, outcome, bytes, held: Some(held) }),
            Out::Written { request, outcome } => self.call(Call::Written { request, outcome }),
            Out::Http { request, outcome, body, held } => self.call(Call::Http { request, outcome, body, held: Some(held) }),
            Out::File { file, picture } => {
                if o.decoding.contains(&file) {
                    o.decoding.retain(|f| *f != file);
                    // A picture the tree stopped showing while it was decoded is let go at once.
                    if o.tree.as_ref().is_some_and(|t| names(t, pui::Picture::File { file })) {
                        o.decoded.insert(file, picture);
                    }
                }
            }
            Out::Sent { job, picture, decoded } => {
                // A newer decode of the same picture is on its way: this one's result is out of date.
                if o.newest.get(&picture) == Some(&job) {
                    o.newest.remove(&picture);
                    match decoded {
                        Some((p, held)) => {
                            // Fresh while no tree that shows it has come: the tree on screen may already be that tree.
                            let shown = o.tree.as_ref().is_some_and(|t| names(t, pui::Picture::Sent { picture }));
                            o.sent.insert(picture, (p, !shown, held));
                        }
                        None => log(&format!("plugin {id}: picture {} is not a picture it may send; not shown", picture.0)),
                    }
                }
            }
            Out::Dropped { zone, files } => {
                if !files.is_empty() {
                    log(&format!("plugin {id}: {} file(s) dropped on {zone}", files.len()));
                    self.call(Call::Drop { zone, files, tree: stamp.tree });
                }
            }
        }
        self.want_pictures();
        Outcome::default()
    }

    /// A job for the plug-ins' I/O loop, which starts with the first. `false` when it could not be handed over.
    fn submit(&mut self, job: IoJob) -> bool {
        if self.worker.is_none() {
            self.worker = self.start_worker("plugin-io", true);
        }
        let Some(w) = self.worker.as_ref() else { return false };
        if w.send(job).is_err() {
            self.worker = None;
            return false;
        }
        self.pending += 1;
        true
    }

    /// A request for the plug-ins' HTTP loop, which starts with the first. `false` when it could not be handed over.
    fn submit_http(&mut self, job: IoJob) -> bool {
        if self.http.is_none() {
            self.http = self.start_worker("plugin-http", false);
        }
        let Some(w) = self.http.as_ref() else { return false };
        if w.send(job).is_err() {
            self.http = None;
            return false;
        }
        self.pending += 1;
        true
    }

    fn start_worker(&self, name: &str, com: bool) -> Option<mpsc::Sender<IoJob>> {
        let (jobs, rx) = mpsc::channel::<IoJob>();
        let turn = worker(rx, self.live.clone(), self.results_to.clone(), self.wake.clone(), self.system.clone(), com);
        self.runner.run(name.into(), turn).then_some(jobs)
    }

    /// The dropped files the tree shows as pictures and that are not decoded yet: as many as the limits let start
    /// now, each counted as the largest a decode gives until it is done; the rest wait for those to come back or for
    /// pictures to go. None once the plug-in stopped.
    fn want_pictures(&mut self) {
        let Some(o) = self.open.as_ref() else { return };
        if o.calls.is_none() {
            return;
        }
        let Some(tree) = o.tree.clone() else { return };
        let stamp = Stamp { gen: o.gen, tree: o.tree_number };
        let mut wanted = Vec::new();
        collect_pictures(&tree.root, &mut |k| {
            if let pui::Picture::File { file } = k {
                if !wanted.contains(&file) {
                    wanted.push(file);
                }
            }
        });
        for file in wanted {
            let Some(o) = self.open.as_mut() else { return };
            if o.decoded.contains_key(&file) || o.decoding.contains(&file) {
                continue;
            }
            let Some((path, size)) = o.files.get(&file).cloned() else {
                // Not a file dropped on this panel: nothing to show.
                o.decoded.insert(file, None);
                continue;
            };
            if size > MAX_PICTURE_FILE {
                o.decoded.insert(file, None);
                continue;
            }
            if o.decoding.len() >= MAX_DECODING {
                return;
            }
            let Some(held) = o.books.take(Hold::Picture, DECODE_RESERVE) else { return };
            o.decoding.push(file);
            if !self.submit(IoJob { stamp, work: Work::File { file, path, held } }) {
                if let Some(o) = self.open.as_mut() {
                    o.decoding.retain(|f| *f != file);
                    o.decoded.insert(file, None);
                }
            }
        }
    }

    /// One step of the plug-in's, carried out. Reads, writes, decodes and 打开所在文件夹 go to the I/O thread and
    /// requests to the HTTP thread, each stamped with the session's generation and holding its count; one the
    /// plug-in's thread found past the limits, or that cannot be handed over, is answered at once.
    fn act(&mut self, step: Step) -> Outcome {
        let id = self.open_id_or_empty();
        let Some(open) = self.open.as_mut() else { return Outcome { closed: true, ..Outcome::default() } };
        let stamp = Stamp { gen: open.gen, tree: open.tree_number };
        match step {
            Step::Ui { tree, number, files } => {
                // The session checked it; checked again, as everything drawn is.
                if let Err(fault) = tree.check() {
                    log(&format!("plugin {id}: stopped; its tree failed the check: {fault:?}"));
                    self.end();
                    return Outcome { closed: true, ..Outcome::default() };
                }
                open.files.extend(files.into_iter().map(|(f, p, s)| (f, (p, s))));
                open.let_go(&tree);
                open.tree = Some(Rc::new(tree));
                open.tree_number = number;
                // The dropped files the tree shows as pictures are decoded on the I/O thread, once each.
                self.want_pictures();
            }
            Step::Read { request, path, size, held } => {
                let outcome = match held {
                    Ok(held) => (!self.submit(IoJob { stamp, work: Work::Read { request, path, budget: size, held } })).then_some(FileOutcome::Failed),
                    Err(outcome) => Some(outcome),
                };
                if let Some(outcome) = outcome {
                    self.call(Call::FileRead { request, outcome, bytes: Vec::new(), held: None });
                }
            }
            Step::Write { request, name, write, beside } => {
                let handed = match write {
                    Some((bytes, held)) => self.submit(IoJob { stamp, work: Work::Write { request, name, bytes, beside, held } }),
                    None => false,
                };
                if !handed {
                    self.call(Call::Written { request, outcome: Err(WriteOutcome::Failed) });
                }
            }
            // On the HTTP thread, one after another.
            Step::Http { request, job } => {
                let handed = match job {
                    Some((job, held)) => self.submit_http(IoJob { stamp, work: Work::Http { request, job, held } }),
                    None => false,
                };
                if !handed {
                    self.call(Call::Http { request, outcome: HttpOutcome::Unreachable, body: Vec::new(), held: None });
                }
            }
            // Each decode holds its own count: an older decode of the same picture still on its way counts until it
            // comes back (its result is then dropped for the newer).
            Step::Picture { picture, bytes, held } => {
                let job = open.next_job;
                open.next_job += 1;
                open.newest.insert(picture, job);
                if !self.submit(IoJob { stamp, work: Work::Sent { job, picture, bytes, held } }) {
                    if let Some(open) = self.open.as_mut() {
                        if open.newest.get(&picture) == Some(&job) {
                            open.newest.remove(&picture);
                        }
                    }
                }
            }
            // The session lets one through per call, in answer to the person's action, for a file this plug-in wrote.
            Step::Reveal { path } => {
                log(&format!("plugin {id}: shows the folder of a file it wrote"));
                self.submit(IoJob { stamp, work: Work::Reveal { path } });
            }
            Step::Notify { text, level } => open.notice = Some(Notice { text, level }),
            Step::Close => {
                log(&format!("plugin {id}: closed itself"));
                self.end();
                return Outcome { closed: true, ..Outcome::default() };
            }
        }
        Outcome::default()
    }

    /// Test builds: the open plug-in's id, for the state file.
    #[cfg(feature = "desktop-tests")]
    pub fn open_id(&self) -> Option<String> {
        self.open_plugin().map(|p| p.id.clone())
    }

    /// Test builds: the open panel's notice, for the state file.
    #[cfg(feature = "desktop-tests")]
    pub fn notice(&self) -> Option<String> {
        self.open.as_ref()?.notice.as_ref().map(|n| n.text.clone())
    }

    /// Tests: takes the threads' results until the plug-in has answered every call and every I/O job is back.
    #[cfg(test)]
    fn settle(&mut self) -> Outcome {
        let mut outcome = Outcome::default();
        while self.pending > 0 || self.open.as_ref().is_some_and(|o| o.busy > 0) {
            let back = self.results.recv_timeout(Duration::from_secs(20)).expect("a result from the plug-ins' threads");
            let o = self.take(back);
            outcome.closed |= o.closed;
            outcome.rows_changed |= o.rows_changed;
        }
        outcome
    }
}

impl Drop for Plugins {
    /// The program ends: an open panel's plug-in is closed (or stopped) as on any close.
    fn drop(&mut self) {
        self.close();
    }
}

/// Whether `now` is the plug-in `was` read again, not another version of it: the same manifest, whatever its keywords
/// (the person's choice on the 已安装 page changes them, not the plug-in).
fn same_installation(was: &Plugin, now: &Plugin) -> bool {
    Plugin { keywords: now.keywords.clone(), ..was.clone() } == *now
}

/// Whether the tree shows `picture` anywhere.
fn names(tree: &Tree, picture: pui::Picture) -> bool {
    let mut found = false;
    collect_pictures(&tree.root, &mut |k| found |= k == picture);
    found
}

/// Every picture the tree names: `picture` components and list rows' icons.
fn collect_pictures(node: &Node, f: &mut dyn FnMut(pui::Picture)) {
    match &node.kind {
        Kind::Column { children } | Kind::Row { children } => children.iter().for_each(|c| collect_pictures(c, f)),
        Kind::Picture { picture, .. } => f(*picture),
        Kind::List { rows } => rows.iter().filter_map(|r| r.icon).for_each(&mut *f),
        _ => {}
    }
}

/// A dropped file as a picture, when it is one and not too large. On the I/O thread.
fn decode_file(path: &Path) -> Option<Picture> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_PICTURE_FILE {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    Picture::from_encoded(&bytes)
}

#[cfg(test)]
mod panel_tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::BTreeMap;
    use std::sync::atomic::{AtomicBool, AtomicU32};
    use std::sync::Mutex;
    use std::time::Instant;

    use ft_plugin_core::manifest::Files;
    use ft_plugin_core::version::Version;
    use ft_plugin_core::API;

    /// No wake: the tests take the results themselves ([`Plugins::settle`]).
    fn quiet() -> Arc<dyn Fn() + Send + Sync> {
        Arc::new(|| {})
    }

    fn plugin(id: &str, keywords: &[&str]) -> Plugin {
        Plugin {
            api: API,
            id: id.into(),
            name: id.to_uppercase(),
            version: Version::parse("1.0.0").unwrap(),
            author: "t".into(),
            description: String::new(),
            keywords: keywords.iter().map(|k| k.to_string()).collect(),
            entry: "p.wasm".into(),
            files: Files { read: true, write: false },
            net: vec![],
            icon: None,
        }
    }

    /// What a scripted plug-in got, in order.
    #[derive(Clone, Debug, PartialEq)]
    enum Got {
        Open,
        Input(String),
        Event(pui::Event),
        File { request: RequestId, outcome: FileOutcome, len: usize },
        Written { request: RequestId, outcome: Result<PathBuf, WriteOutcome> },
        Http { request: RequestId, outcome: HttpOutcome, len: usize },
        Close,
    }

    type Seen = Arc<Mutex<Vec<Got>>>;
    type FileMap = Arc<Mutex<BTreeMap<FileId, Dropped>>>;
    type Pictures = Arc<Mutex<HashMap<PictureId, Vec<u8>>>>;

    /// What a script sees besides the message: the files dropped so far and the plug-in's stop.
    struct Ctx<'a> {
        files: &'a BTreeMap<FileId, Dropped>,
        stop: &'a Stop,
    }

    type Script = Box<dyn FnMut(&Got, &Ctx) -> Result<Vec<Action>, Fault> + Send>;

    /// A plug-in run by a closure in place of the session: it numbers dropped files as the session does and tells
    /// them as a `dropped` event; every message it gets is recorded.
    struct Scripted {
        script: Script,
        seen: Seen,
        files: FileMap,
        next_file: u32,
        pictures: Pictures,
        stop: Stop,
    }

    impl Scripted {
        fn got(&mut self, got: Got) -> Result<Vec<Action>, Fault> {
            self.seen.lock().unwrap().push(got.clone());
            let files = self.files.lock().unwrap().clone();
            (self.script)(&got, &Ctx { files: &files, stop: &self.stop })
        }
    }

    impl Running for Scripted {
        fn input(&mut self, text: &str) -> Result<Vec<Action>, Fault> {
            self.got(Got::Input(text.into()))
        }
        fn event(&mut self, event: pui::Event) -> Result<Vec<Action>, Fault> {
            self.got(Got::Event(event))
        }
        fn drop_files(&mut self, zone: &str, files: Vec<Dropped>) -> Result<Vec<Action>, Fault> {
            let mut told = Vec::new();
            for d in files {
                self.next_file += 1;
                let file = FileId(self.next_file);
                told.push(pui::DroppedFile { file, name: d.name.clone(), size: d.size });
                self.files.lock().unwrap().insert(file, d);
            }
            self.got(Got::Event(pui::Event::Dropped { id: zone.into(), files: told }))
        }
        fn file_read(&mut self, request: RequestId, outcome: FileOutcome, bytes: Vec<u8>) -> Result<Vec<Action>, Fault> {
            self.got(Got::File { request, outcome, len: bytes.len() })
        }
        fn written(&mut self, request: RequestId, outcome: Result<PathBuf, WriteOutcome>) -> Result<Vec<Action>, Fault> {
            self.got(Got::Written { request, outcome })
        }
        fn http(&mut self, request: RequestId, outcome: HttpOutcome, body: Vec<u8>) -> Result<Vec<Action>, Fault> {
            self.got(Got::Http { request, outcome, len: body.len() })
        }
        fn close(&mut self) -> Result<Vec<Action>, Fault> {
            self.got(Got::Close)
        }
        fn picture(&self, id: PictureId) -> Option<Vec<u8>> {
            self.pictures.lock().unwrap().get(&id).cloned()
        }
        fn file(&self, id: FileId) -> Option<Dropped> {
            self.files.lock().unwrap().get(&id).cloned()
        }
    }

    /// The plug-ins, the first of which opens as the scripted one (once).
    struct Once(Vec<Plugin>, RefCell<Option<Script>>, Seen, FileMap, Pictures);

    impl Runtime for Once {
        fn plugins(&self) -> &[Plugin] {
            &self.0
        }
        fn icon(&self, _: &str) -> Option<Vec<u8>> {
            None
        }
        fn opener(&self, _: &str) -> Option<Opener> {
            let script = self.1.borrow_mut().take()?;
            let (seen, files, pictures) = (self.2.clone(), self.3.clone(), self.4.clone());
            Some(Box::new(move |stop: Stop| {
                let mut s = Scripted { script, seen, files, next_file: 0, pictures, stop };
                let first = s.got(Got::Open)?;
                Ok((Box::new(s) as Box<dyn Running>, first))
            }))
        }
    }

    struct Harness {
        p: Plugins,
        seen: Seen,
        files: FileMap,
        pictures: Pictures,
    }

    fn scripted_among(plugins: Vec<Plugin>, script: Script) -> Harness {
        let (seen, files, pictures): (Seen, FileMap, Pictures) = Default::default();
        let p = Plugins::new(Box::new(Once(plugins, RefCell::new(Some(script)), seen.clone(), files.clone(), pictures.clone())), quiet());
        Harness { p, seen, files, pictures }
    }

    fn scripted(script: Script) -> Harness {
        scripted_among(vec![plugin("p", &["p"])], script)
    }

    fn ui(root: Node) -> Action {
        Action::Ui(Tree { root })
    }

    fn node(id: &str, kind: Kind) -> Node {
        Node { id: id.into(), kind }
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ft-plugin-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Takes one result from the plug-ins' threads, as one wake of the window's thread would.
    fn one(p: &mut Plugins) -> Outcome {
        let back = p.results.recv_timeout(Duration::from_secs(20)).expect("a result from the plug-ins' threads");
        p.take(back)
    }

    /// Takes results until the plug-in has answered every call, leaving the I/O thread's for later.
    fn answered(p: &mut Plugins) {
        while p.open.as_ref().is_some_and(|o| o.busy > 0) {
            one(p);
        }
    }

    /// A drop on zone `id`: its paths are looked at on the I/O thread, then the files handed to the plug-in, which
    /// answers; the other I/O results are left for later.
    fn drop_on(p: &mut Plugins, id: &str, paths: Vec<PathBuf>) {
        let before = p.pending;
        p.panel_event(PanelEvent::Dropped { id: id.into(), paths });
        while p.pending > before {
            one(p);
        }
        answered(p);
    }

    /// Waits until no plug-in thread is alive; how long it took.
    fn threads_end(p: &Plugins, within: Duration) -> Duration {
        let t = Instant::now();
        while p.alive.load(Ordering::Acquire) > 0 {
            assert!(t.elapsed() < within, "a plug-in thread is still alive after {:?}", t.elapsed());
            std::thread::sleep(Duration::from_millis(10));
        }
        t.elapsed()
    }

    #[test]
    fn the_first_word_finds_the_keywords_it_begins_and_marks_them() {
        let plugins = [plugin("img", &["tinyimg", "img"]), plugin("conv", &["convert", "换算"])];
        assert_eq!(matches(&plugins, ""), []);
        assert_eq!(matches(&plugins, "   "), []);
        let found = matches(&plugins, "Ti");
        assert_eq!(found, [Match { index: 0, on: MatchOn::Keyword, pass_rest: true, keyword: "tinyimg".into(), exact: false, marks: vec![0, 1] }]);
        let found = matches(&plugins, "img a.png");
        assert_eq!(
            found,
            [Match { index: 0, on: MatchOn::Keyword, pass_rest: true, keyword: "img".into(), exact: true, marks: vec![0, 1, 2] }],
            "the exact keyword is preferred"
        );
        assert_eq!(rest_of("img  a.png b.png"), "a.png b.png");
        assert_eq!(rest_of("img"), "");
        let found = matches(&plugins, "换");
        assert_eq!(found, [Match { index: 1, on: MatchOn::Keyword, pass_rest: true, keyword: "换算".into(), exact: false, marks: vec![0] }]);
        assert_eq!(
            matches(&plugins, "con"),
            [Match { index: 1, on: MatchOn::Keyword, pass_rest: true, keyword: "convert".into(), exact: false, marks: vec![0, 1, 2] }]
        );
        assert_eq!(matches(&plugins, "tinyimgx"), [], "longer than the keyword");
        assert_eq!(matches(&plugins, "c").len(), 1);
    }

    #[test]
    fn compression_matches_both_scripts_pinyin_and_english_with_visible_marks() {
        let plugin = Plugin { name: "图片压缩".into(), ..plugin("tinyimg", &["tiny"]) };
        let mut h = scripted_among(vec![plugin], Box::new(|_, _| Ok(vec![])));
        for (q, exact, on) in [
            ("compress", true, MatchOn::Alias),
            ("comp", false, MatchOn::Alias),
            ("壓縮", true, MatchOn::Alias),
            ("压缩", true, MatchOn::Alias),
            ("壓", false, MatchOn::Name),
            ("yasuo", false, MatchOn::Alias),
            ("ys", false, MatchOn::Alias),
            ("tpys", false, MatchOn::Name),
            ("圖片壓縮", true, MatchOn::Name),
            ("image compress", true, MatchOn::Alias),
            ("tinyimg", true, MatchOn::Alias),
            ("nyim", false, MatchOn::Alias),
        ] {
            h.p.text_changed(q);
            assert_eq!(h.p.selected(), exact.then_some(0), "{q}");
            let hits = h.p.matches(q);
            assert_eq!(hits.len(), 1, "{q}");
            assert_eq!(hits[0].on, on, "{q}");
            let lines = h.p.lines(q, MAX_ROWS);
            let SceneLine::Row { name, second: Some(second), .. } = &lines[0] else { panic!("{q}") };
            assert_eq!(name.text, "图片压缩");
            assert_eq!(name.marks.is_empty(), on != MatchOn::Name);
            assert_eq!(second.marks.is_empty(), on == MatchOn::Name);
            for line in [name, second] {
                assert!(line.marks.iter().all(|&i| (i as usize) < line.text.chars().count()), "{q}");
            }
        }
        assert_eq!(h.p.open_row(0, "image compress").as_deref(), Some(""));
        h.p.settle();
        assert_eq!(*h.seen.lock().unwrap(), [Got::Open]);
    }

    #[test]
    fn localized_keywords_and_names_only_forward_unconsumed_input() {
        let tool = Plugin { name: "Text Assistant".into(), ..plugin("tool", &["翻譯"]) };
        let mut h = scripted_among(vec![tool], Box::new(|_, _| Ok(vec![])));
        for q in ["翻译", "翻譯", "fanyi", "fy", "translate"] {
            assert_eq!(h.p.matches(q).len(), 1, "{q}");
        }
        assert_eq!(h.p.open_row(0, "翻译  hello world").as_deref(), Some("hello world"));
        h.p.settle();
        assert_eq!(*h.seen.lock().unwrap(), [Got::Open, Got::Input("hello world".into())]);
    }

    #[test]
    fn only_the_complete_multiword_name_selects_the_plugin_and_consumes_the_line() {
        let tool = Plugin { name: "Text Assistant".into(), ..plugin("tool", &["helper"]) };
        let mut h = scripted_among(vec![tool], Box::new(|_, _| Ok(vec![])));
        for (query, exact) in [("text assist", false), ("Text Assistant", true)] {
            let hit = &h.p.matches(query)[0];
            assert_eq!(hit.on, MatchOn::Name);
            assert_eq!(hit.exact, exact);
            assert!(!hit.pass_rest);
            h.p.text_changed(query);
            assert_eq!(h.p.selected(), exact.then_some(0));
        }
        assert_eq!(h.p.open_row(0, "Text Assistant").as_deref(), Some(""));
        h.p.settle();
        assert_eq!(*h.seen.lock().unwrap(), [Got::Open]);
    }

    #[test]
    fn the_arrow_keys_walk_the_rows_and_the_picks_as_one_column() {
        // Two rows over three picks.
        assert_eq!(move_selection(Arrow::Down, Some(0), 2, 3, Some(0)), Move::Select(Some(1)));
        assert_eq!(move_selection(Arrow::Down, Some(1), 2, 3, Some(0)), Move::Select(None), "into the first pick");
        assert_eq!(move_selection(Arrow::Down, None, 2, 3, Some(0)), Move::Session);
        assert_eq!(move_selection(Arrow::Down, None, 2, 3, Some(2)), Move::SessionThen(Some(0)), "round to the first row");
        assert_eq!(move_selection(Arrow::Up, None, 2, 3, Some(1)), Move::Session);
        assert_eq!(move_selection(Arrow::Up, None, 2, 3, Some(0)), Move::Select(Some(1)), "up into the last row");
        assert_eq!(move_selection(Arrow::Up, Some(1), 2, 3, Some(0)), Move::Select(Some(0)));
        assert_eq!(move_selection(Arrow::Up, Some(0), 2, 3, Some(0)), Move::SessionThen(None), "round to the last pick");
        // Rows alone.
        assert_eq!(move_selection(Arrow::Down, Some(1), 2, 0, None), Move::Select(Some(0)));
        assert_eq!(move_selection(Arrow::Up, Some(0), 2, 0, None), Move::Select(Some(1)));
        assert_eq!(move_selection(Arrow::Up, None, 2, 0, None), Move::Select(Some(1)));
        assert_eq!(move_selection(Arrow::Down, None, 1, 0, None), Move::SessionThen(Some(0)));
        // No rows: the session's.
        assert_eq!(move_selection(Arrow::Down, None, 0, 3, Some(0)), Move::Session);
    }

    /// The mock plug-in through the whole path: opened by its keyword with a first input on its own thread, its tree
    /// drawn, a dropped file numbered and read back, a notice shown, a row button acted on, a sent picture, and its
    /// own close.
    #[test]
    fn the_mock_opens_takes_a_drop_reads_it_and_closes() {
        let mut p = Plugins::new(Box::new(mock::MockRuntime::new()), quiet());
        assert_eq!(p.lines("mo", MAX_ROWS).len(), 1);
        assert_eq!(p.selected(), None, "a prefix selects nothing");
        p.text_changed("mock 你好");
        assert_eq!(p.selected(), Some(0), "the whole keyword selects the row");
        assert!(p.open_row(0, "mock 你好").is_some());
        assert!(p.is_open());
        assert_eq!(p.open_plugin().map(|x| x.id.as_str()), Some(mock::ID));
        p.settle();
        let scene = p.panel_scene().expect("a tree");
        assert!(scene.tree.find("input").is_some_and(|n| matches!(&n.kind, Kind::Text { text, .. } if text.contains("你好"))), "{:?}", scene.tree);
        assert!(p.panel_height().unwrap() > 0.0);

        let dir = temp_dir("mock");
        let png = dir.join("one.png");
        let mut bytes = Vec::new();
        image_png(&mut bytes);
        std::fs::write(&png, &bytes).unwrap();
        let missing = dir.join("gone.png");
        let out = p.panel_event(PanelEvent::Dropped { id: "drop".into(), paths: vec![png.clone(), missing, dir.clone()] });
        assert!(!out.closed);
        assert!(p.panel_scene().unwrap().pictures.is_empty(), "nothing is read or decoded on the window's thread");
        assert!(!p.settle().closed);
        let scene = p.panel_scene().unwrap();
        let Some(Kind::List { rows }) = scene.tree.find("files").map(|n| &n.kind) else { panic!("{:?}", scene.tree) };
        assert_eq!(rows.len(), 1, "the missing file and the folder were not handed over");
        assert_eq!(rows[0].title, "one.png");
        assert_eq!(rows[0].subtitle, format!("{} 字节", bytes.len()));
        assert_eq!(scene.notice, Some(Notice { text: format!("读到 {} 字节", bytes.len()), level: Level::Info }), "the mock read the file back through the program");
        assert_eq!(scene.pictures.len(), 1, "the dropped picture is decoded for the preview: {:?}", scene.pictures);

        assert!(p.open.as_ref().unwrap().count(Hold::Picture) > 0);
        p.panel_event(PanelEvent::Component(pui::Event::RowButton { list: "files".into(), row: rows[0].id.clone(), button: "remove".into() }));
        p.settle();
        let scene = p.panel_scene().unwrap();
        assert!(matches!(scene.tree.find("files").map(|n| &n.kind), Some(Kind::List { rows }) if rows.is_empty()));
        let o = p.open.as_ref().unwrap();
        assert!(o.decoded.is_empty() && o.count(Hold::Picture) == 0, "the removed file's picture is let go at once");

        p.panel_event(PanelEvent::Component(pui::Event::Clicked { id: "picture".into() }));
        p.settle();
        let scene = p.panel_scene().unwrap();
        assert!(scene.pictures.iter().any(|(k, _)| *k == pui::Picture::Sent { picture: PictureId(1) }), "the picture the mock sent is decoded");

        p.panel_event(PanelEvent::Component(pui::Event::Clicked { id: "close".into() }));
        assert!(p.settle().closed && !p.is_open(), "the plug-in closed itself");
        threads_end(&p, Duration::from_secs(5));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A plug-in that faults (other than running out of time) is stopped and its panel is gone.
    #[test]
    fn a_fault_stops_the_plugin() {
        let mut h = scripted_among(
            vec![plugin("bad", &["bad"])],
            Box::new(|m, _| match m {
                Got::Open => Ok(vec![ui(node("r", Kind::Divider))]),
                Got::Input(_) => Err(Fault::Bytes),
                _ => Ok(Vec::new()),
            }),
        );
        assert!(h.p.open_row(0, "bad").is_some());
        h.p.settle();
        assert!(h.p.panel_scene().is_some());
        h.p.input("x");
        assert_eq!(h.p.settle(), Outcome { closed: true, ..Outcome::default() });
        assert!(!h.p.is_open());
        assert_eq!(h.p.lines("bad", MAX_ROWS).len(), 1, "the rows are back");
        threads_end(&h.p, Duration::from_secs(5));
    }

    /// Until its first tree comes, the panel says it is starting; the plug-in starts on its own thread, so the
    /// window's thread does not wait for it.
    #[test]
    fn the_panel_says_it_is_starting_until_the_first_tree() {
        let (go, wait) = mpsc::channel::<()>();
        let wait = Mutex::new(wait);
        let mut h = scripted(Box::new(move |m, _| {
            if *m == Got::Open {
                let _ = wait.lock().unwrap().recv_timeout(Duration::from_secs(20));
            }
            Ok(vec![ui(node("r", Kind::Divider))])
        }));
        assert!(h.p.open_row(0, "p").is_some());
        let scene = h.p.panel_scene().expect("a panel");
        assert!(matches!(&scene.tree.root.kind, Kind::Text { text, .. } if text == STARTING), "{:?}", scene.tree);
        go.send(()).unwrap();
        h.p.settle();
        assert_eq!(h.p.panel_scene().unwrap().tree.root.id, "r");
        h.p.close();
    }

    /// Fix round 1, item 3: with tinyimg and tiny installed, `tiny` puts tiny's row (the exact keyword) first and
    /// selects it, so Enter opens tiny; the order inside each group stays the plug-ins' own.
    #[test]
    fn an_exact_keyword_comes_first_whatever_the_order() {
        let plugins = [plugin("tinyimg", &["tinyimg"]), plugin("tiny", &["tiny"]), plugin("tinted", &["tinted"]), plugin("ti", &["ti"])];
        let found: Vec<usize> = matches(&plugins, "tiny").iter().map(|m| m.index).collect();
        assert_eq!(found, [1, 0], "the exact one first");
        let found: Vec<(usize, bool)> = matches(&plugins, "ti").iter().map(|m| (m.index, m.exact)).collect();
        assert_eq!(found, [(3, true), (0, false), (1, false), (2, false)], "the others keep their order");
        let mut h = scripted_among(plugins.to_vec(), Box::new(|_, _| Ok(vec![ui(node("r", Kind::Divider))])));
        h.p.text_changed("tiny");
        assert_eq!(h.p.selected(), Some(0));
        assert!(h.p.open_row(0, "tiny").is_some());
        assert_eq!(h.p.open_plugin().map(|x| x.id.as_str()), Some("tiny"));
        h.p.close();
    }

    /// Fix round 1, item 2: at most three plug-in rows, and the session always keeps a line.
    #[test]
    fn the_rows_are_capped_and_leave_the_session_a_line() {
        assert_eq!(rows_shown(1, 8), 1);
        assert_eq!(rows_shown(8, 8), MAX_ROWS);
        assert_eq!(rows_shown(5, 3), 2);
        assert_eq!(rows_shown(2, 1), 0);
        assert_eq!(rows_shown(0, 8), 0);
        let many: Vec<Plugin> = (0..6).map(|i| plugin(&format!("p{i}"), &[&format!("kw{i}")])).collect();
        let h = scripted_among(many, Box::new(|_, _| Ok(Vec::new())));
        assert_eq!(h.p.lines("kw", rows_shown(6, 8)).len(), MAX_ROWS);
    }

    /// Fix round 1, item 4: the program putting a text in the box (Esc clearing it) forgets a row selected for the
    /// text before.
    #[test]
    fn a_text_set_by_the_program_forgets_the_rows_selection() {
        let mut p = Plugins::new(Box::new(mock::MockRuntime::new()), quiet());
        p.text_changed("mock");
        assert_eq!(p.selected(), Some(0));
        p.text_changed("");
        assert_eq!(p.selected(), None);
    }

    /// Fix round 1, item 7: two events queued behind each other, the first of which changed the tree: the second is
    /// checked against the tree on screen and dropped when its button went, was disabled, its row or row button
    /// went, its field became something else, or its drop zone went (no file is handed over then).
    #[test]
    fn an_event_that_no_longer_fits_the_tree_is_dropped() {
        let full = || {
            node(
                "root",
                Kind::Column {
                    children: vec![
                        node("go", Kind::Button { label: "go".into(), enabled: true }),
                        node("f", Kind::TextField { value: String::new(), placeholder: String::new(), masked: false }),
                        node(
                            "l",
                            Kind::List {
                                rows: vec![pui::ListRow {
                                    id: "a".into(),
                                    icon: None,
                                    title: "a".into(),
                                    subtitle: String::new(),
                                    right: String::new(),
                                    buttons: vec![pui::RowButton { id: "rm".into(), label: "rm".into() }],
                                }],
                            },
                        ),
                        node("drop", Kind::DropZone { label: "d".into(), accept: vec!["png".into()], multiple: false }),
                    ],
                },
            )
        };
        let bare = || {
            node(
                "root",
                Kind::Column {
                    children: vec![
                        node("go", Kind::Button { label: "go".into(), enabled: false }),
                        node("f", Kind::Text { text: String::new(), style: TextStyle::Body }),
                        node("l", Kind::List { rows: vec![] }),
                    ],
                },
            )
        };
        let mut h = scripted(Box::new(move |m, _| match m {
            Got::Open => Ok(vec![ui(full())]),
            Got::Event(pui::Event::Clicked { .. }) => Ok(vec![ui(bare())]),
            _ => Ok(Vec::new()),
        }));
        assert!(h.p.open_row(0, "p").is_some());
        h.p.settle();
        let events = |seen: &Seen| seen.lock().unwrap().iter().filter(|m| matches!(m, Got::Event(_))).count();
        // Round 2, item 1: no settle between them. Every event below is made on the tree on screen, where go is
        // enabled and every component is there, so the window's own check passes each; they queue behind the first
        // click, which disables go, and the plug-in's thread checks each against the tree the session gave since.
        h.p.panel_event(PanelEvent::Component(pui::Event::Clicked { id: "go".into() }));
        let stale = [
            pui::Event::Clicked { id: "go".into() },
            pui::Event::Clicked { id: "gone".into() },
            pui::Event::Changed { id: "f".into(), value: "x".into() },
            pui::Event::Submitted { id: "f".into(), value: "x".into() },
            pui::Event::RowClicked { list: "l".into(), row: "a".into() },
            pui::Event::RowButton { list: "l".into(), row: "a".into(), button: "rm".into() },
        ];
        for e in stale {
            h.p.panel_event(PanelEvent::Component(e));
        }
        let dir = temp_dir("stale");
        let png = dir.join("a.png");
        std::fs::write(&png, b"x").unwrap();
        h.p.panel_event(PanelEvent::Dropped { id: "drop".into(), paths: vec![png] });
        assert_eq!(h.p.open.as_ref().unwrap().tree_number, 1, "all of it made on the first tree");
        h.p.settle();
        assert_eq!(events(&h.seen), 1, "only the first click reached the plug-in: {:?}", h.seen.lock().unwrap());
        assert_eq!(h.p.open.as_ref().unwrap().tree_number, 2);
        assert!(h.files.lock().unwrap().is_empty(), "no file was handed over");
        h.p.close();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Round 2, item 2: a drop's paths are looked at on the I/O thread: the ones the zone's extensions do not take,
    /// gone paths and folders out first, and only then the first of the rest for a zone that takes one file, so a
    /// gone or unaccepted first path does not push out a good second one.
    #[test]
    fn a_drop_filters_before_it_takes_the_one_file() {
        let dir = temp_dir("drop");
        let folder = dir.join("folder.png");
        std::fs::create_dir_all(&folder).unwrap();
        let (txt, png, png2) = (dir.join("b.txt"), dir.join("c.png"), dir.join("d.PNG"));
        std::fs::write(&txt, b"t").unwrap();
        std::fs::write(&png, b"pp").unwrap();
        std::fs::write(&png2, b"ppp").unwrap();
        let paths = vec![folder.clone(), dir.join("gone.png"), txt.clone(), png.clone(), png2.clone()];
        let one = |p: &PathBuf, size| Dropped { path: p.clone(), name: p.file_name().unwrap().to_string_lossy().into_owned(), size };
        assert_eq!(dropped_files(&paths, &["png".into()], false), [one(&png, 2)]);
        assert_eq!(dropped_files(&paths, &["png".into()], true), [one(&png, 2), one(&png2, 3)]);
        assert_eq!(dropped_files(&paths, &[], false), [one(&txt, 1)], "no list: the first file, past the folder and the gone one");
        assert_eq!(dropped_files(&paths, &["gif".into()], true), []);
        let many: Vec<PathBuf> = std::iter::repeat_n(png.clone(), MAX_LOOKED + 10).collect();
        assert_eq!(dropped_files(&many, &[], true).len(), MAX_DROPPED, "at most this many handed on");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Fix round 1, item 5: reads go to the I/O thread; while their bytes are on their way, a read past the
    /// program's limit (in bytes, or in reads) is answered `failed` at once instead of waiting with them.
    #[test]
    fn reads_on_their_way_are_bounded() {
        let dir = temp_dir("reads");
        let small = dir.join("s.bin");
        std::fs::write(&small, b"12345").unwrap();
        let mut h = scripted(Box::new(|m, ctx| {
            let read = |request: u32, file: u32| Action::Read { request: RequestId(request), file: FileId(file), path: ctx.files[&FileId(file)].path.clone() };
            Ok(match m {
                Got::Open => vec![ui(node("r", Kind::Divider))],
                Got::Input(text) if text == "big" => vec![read(1, 50), read(2, 50)],
                Got::Input(text) if text == "many" => (10..10 + MAX_READS as u32 + 1).map(|r| read(r, 51)).collect(),
                _ => Vec::new(),
            })
        }));
        // Counted by its size when dropped: a file that was as large as the limit then.
        h.files.lock().unwrap().insert(FileId(50), Dropped { path: small.clone(), name: "s.bin".into(), size: MAX_READING });
        h.files.lock().unwrap().insert(FileId(51), Dropped { path: small.clone(), name: "s.bin".into(), size: 5 });
        assert!(h.p.open_row(0, "p").is_some());
        h.p.settle();
        let answers = |seen: &Seen| seen.lock().unwrap().iter().filter_map(|m| if let Got::File { request, outcome, len } = m { Some((request.0, outcome.clone(), *len)) } else { None }).collect::<Vec<_>>();
        h.p.input("big");
        answered(&mut h.p);
        assert_eq!(h.p.pending, 1, "the first read went to the I/O thread");
        h.p.settle();
        assert_eq!(answers(&h.seen), [(2, FileOutcome::Failed, 0), (1, FileOutcome::Data { size: 5 }, 5)], "the second would have gone past the bytes on their way");
        assert_eq!(h.p.open.as_ref().unwrap().count(Hold::Read), 0, "nothing is counted once answered");
        h.seen.lock().unwrap().clear();
        h.p.input("many");
        h.p.settle();
        let now = answers(&h.seen);
        assert_eq!(now[0], (10 + MAX_READS as u32, FileOutcome::Failed, 0), "one more than the reads on their way, answered first");
        assert_eq!(now.len(), MAX_READS + 1);
        h.p.close();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Fix round 1, item 5: hundreds of dropped pictures are decoded on the I/O thread a few at a time and within the
    /// pictures' limit; pictures the plug-in sends past the limit are not kept; what the tree stops showing is let
    /// go at once.
    #[test]
    fn pictures_are_decoded_off_the_thread_within_the_limit_and_let_go() {
        let dir = temp_dir("pictures");
        let mut png = Vec::new();
        image_png(&mut png);
        let paths: Vec<PathBuf> = (0..200)
            .map(|i| {
                let path = dir.join(format!("{i}.png"));
                std::fs::write(&path, &png).unwrap();
                path
            })
            .collect();
        let mut shown = true;
        let mut dropped: Vec<FileId> = Vec::new();
        let pictures: Pictures = Pictures::default();
        let sent_pictures = pictures.clone();
        let mut h = scripted(Box::new(move |m, _| {
            let mut out = Vec::new();
            match m {
                Got::Event(pui::Event::Dropped { files, .. }) => dropped.extend(files.iter().map(|f| f.file)),
                Got::Event(pui::Event::Clicked { id }) if id == "clear" => shown = false,
                Got::Event(pui::Event::Clicked { id }) if id == "send" => {
                    let mut big = Vec::new();
                    image_png(&mut big);
                    for i in 1..=40 {
                        sent_pictures.lock().unwrap().insert(PictureId(i), big.clone());
                        out.push(Action::Picture(PictureId(i)));
                    }
                }
                _ => {}
            }
            let rows = if shown {
                dropped.iter().map(|f| pui::ListRow { id: format!("f{}", f.0), icon: Some(pui::Picture::File { file: *f }), title: "x".into(), subtitle: String::new(), right: String::new(), buttons: vec![] }).collect()
            } else {
                Vec::new()
            };
            let sent: Vec<Node> = (1..=40).map(|i| node(&format!("s{i}"), Kind::Picture { picture: pui::Picture::Sent { picture: PictureId(i) }, caption: String::new() })).collect();
            let mut children = vec![
                node("drop", Kind::DropZone { label: "d".into(), accept: vec![], multiple: true }),
                node("clear", Kind::Button { label: "c".into(), enabled: true }),
                node("send", Kind::Button { label: "s".into(), enabled: true }),
                node("l", Kind::List { rows }),
            ];
            if shown {
                children.extend(sent);
            }
            out.push(ui(node("root", Kind::Column { children })));
            Ok(out)
        }));
        h.pictures = pictures;
        assert!(h.p.open_row(0, "p").is_some());
        h.p.settle();
        drop_on(&mut h.p, "drop", paths);
        let o = h.p.open.as_ref().unwrap();
        assert_eq!(o.files.len(), 200, "the tree's files, as the plug-in numbered them");
        assert!(o.decoding.len() <= MAX_DECODING && h.p.pending <= MAX_DECODING, "a few at a time: {} {}", o.decoding.len(), h.p.pending);
        assert!(o.decoded.is_empty(), "nothing decoded on the window's thread");
        // As the results come back, more start, until every one is decoded.
        while h.p.pending > 0 {
            one(&mut h.p);
            let o = h.p.open.as_ref().unwrap();
            assert!(o.decoding.len() <= MAX_DECODING && o.count(Hold::Picture) <= MAX_PICTURE_BYTES);
        }
        assert_eq!(h.p.panel_scene().unwrap().pictures.len(), 200);
        h.p.panel_event(PanelEvent::Component(pui::Event::Clicked { id: "send".into() }));
        answered(&mut h.p);
        let o = h.p.open.as_ref().unwrap();
        assert!(o.count(Hold::Picture) <= MAX_PICTURE_BYTES, "{}", o.count(Hold::Picture));
        assert!(o.newest.len() < 40, "the ones past the limit are not kept: {}", o.newest.len());
        h.p.settle();
        assert!(h.p.open.as_ref().unwrap().count(Hold::Picture) <= MAX_PICTURE_BYTES);
        h.p.panel_event(PanelEvent::Component(pui::Event::Clicked { id: "clear".into() }));
        answered(&mut h.p);
        let o = h.p.open.as_ref().unwrap();
        assert!(o.decoded.is_empty() && o.sent.is_empty(), "let go with the tree that stopped showing them");
        assert_eq!(o.count(Hold::Picture), 0);
        h.p.close();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// #61, Stop: closing the panel (Esc, the window's hide) while the plug-in is at work stops it at once; its
    /// thread ends within moments, not when the work would have.
    #[test]
    fn closing_a_plugin_at_work_stops_it() {
        let mut p = Plugins::new(Box::new(mock::MockRuntime::new()), quiet());
        assert!(p.open_row(0, "mock").is_some());
        p.settle();
        p.panel_event(PanelEvent::Component(pui::Event::Clicked { id: "busy".into() }));
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(p.alive.load(Ordering::Acquire), 1, "at work");
        assert!(p.open.as_ref().unwrap().busy > 0);
        p.close();
        assert!(!p.is_open());
        let took = threads_end(&p, Duration::from_secs(5));
        assert!(took < Duration::from_secs(2), "{took:?}");
    }

    /// #61, Stop: an idle plug-in is told `Close`; one that does not finish its `Close` is stopped after the grace,
    /// and its thread ends then.
    #[test]
    fn a_plugin_that_hangs_in_its_close_is_stopped_after_the_grace() {
        let mut h = scripted(Box::new(|m, ctx| match m {
            Got::Close => loop {
                if ctx.stop.is_stopped() {
                    return Err(Fault::Trap(Trap::Cancelled));
                }
                std::thread::sleep(Duration::from_millis(5));
            },
            _ => Ok(vec![ui(node("r", Kind::Divider))]),
        }));
        assert!(h.p.open_row(0, "p").is_some());
        h.p.settle();
        h.p.close();
        let took = threads_end(&h.p, CLOSE_GRACE + Duration::from_secs(5));
        assert!(took >= CLOSE_GRACE - Duration::from_millis(200), "stopped only after the grace: {took:?}");
        assert_eq!(h.seen.lock().unwrap().last(), Some(&Got::Close), "it was told");

        // A plug-in that closes at once ends at once.
        let mut h = scripted(Box::new(|_, _| Ok(vec![ui(node("r", Kind::Divider))])));
        assert!(h.p.open_row(0, "p").is_some());
        h.p.settle();
        h.p.close();
        let took = threads_end(&h.p, Duration::from_secs(5));
        assert!(took < Duration::from_secs(1), "{took:?}");
        assert_eq!(h.seen.lock().unwrap().last(), Some(&Got::Close));
    }

    /// #61, `Trap::Time`: a plug-in out of time leaves its panel up saying so; it takes nothing more, and the person
    /// closes the panel.
    #[test]
    fn a_plugin_out_of_time_says_so_on_its_panel() {
        let mut p = Plugins::new(Box::new(mock::MockRuntime::new()), quiet());
        assert!(p.open_row(0, "mock").is_some());
        p.settle();
        p.panel_event(PanelEvent::Component(pui::Event::Clicked { id: "timeout".into() }));
        assert!(!p.settle().closed, "the panel stays");
        assert!(p.is_open());
        let scene = p.panel_scene().unwrap();
        assert_eq!(scene.notice, Some(Notice { text: TIMED_OUT.into(), level: Level::Error }));
        assert!(scene.tree.find("busy").is_some(), "the last tree stays under it");
        p.input("more");
        assert_eq!(p.open.as_ref().unwrap().busy, 0, "nothing more goes to it");
        threads_end(&p, Duration::from_secs(5));
        p.close();
        assert!(!p.is_open());
    }

    /// #61: a written file goes beside the dropped one or into Downloads, under its name or the next free one, never
    /// over a file that is there, and carries the mark of the web.
    #[test]
    fn writes_never_overwrite_and_carry_the_mark_of_the_web() {
        let dir = temp_dir("write");
        let (dropped, downloads) = (dir.join("in"), dir.join("downloads"));
        std::fs::create_dir_all(&dropped).unwrap();
        std::fs::create_dir_all(&downloads).unwrap();
        let original = dropped.join("a.png");
        std::fs::write(&original, b"original").unwrap();
        let mark = |p: &Path| {
            let mut s = p.as_os_str().to_owned();
            s.push(":Zone.Identifier");
            std::fs::read_to_string(PathBuf::from(s)).ok()
        };
        let none = || -> Option<PathBuf> { panic!("Downloads is not asked for a write beside a file") };
        let first = write_out("a.png", b"one", Some(&original), none).unwrap();
        assert_eq!(first, dropped.join("a (1).png"), "the dropped file's own name is taken");
        assert_eq!(std::fs::read(&original).unwrap(), b"original", "the dropped file is untouched");
        let second = write_out("a.png", b"two", Some(&original), none).unwrap();
        assert_eq!(second, dropped.join("a (2).png"));
        assert_eq!(std::fs::read(&first).unwrap(), b"one", "nor is the one written before");
        assert_eq!(mark(&first).as_deref(), Some(ZONE_MARK));
        assert_eq!(mark(&second).as_deref(), Some(ZONE_MARK));
        let other = write_out("a (compressed).png", b"c", Some(&original), none).unwrap();
        assert_eq!(other, dropped.join("a (compressed).png"));

        let out = write_out("out.txt", b"x", None, || Some(downloads.clone())).unwrap();
        assert_eq!(out, downloads.join("out.txt"));
        assert_eq!(mark(&out).as_deref(), Some(ZONE_MARK));
        assert_eq!(write_out("README", b"1", None, || Some(downloads.clone())).unwrap(), downloads.join("README"));
        assert_eq!(write_out("README", b"2", None, || Some(downloads.clone())).unwrap(), downloads.join("README (1)"));
        // A folder of that name is not written over either.
        std::fs::create_dir_all(downloads.join("d.txt")).unwrap();
        assert_eq!(write_out("d.txt", b"3", None, || Some(downloads.clone())).unwrap(), downloads.join("d (1).txt"));
        assert_eq!(write_out("x.txt", b"4", None, || None), Err(WriteOutcome::Failed), "no Downloads folder");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// #61: the mock writes through the program, beside the file dropped on it (写文件 waits for one), and
    /// 打开所在文件夹 shows the file it wrote, on the I/O thread.
    #[test]
    fn a_written_file_is_answered_and_its_folder_shown() {
        let dir = temp_dir("written");
        let downloads = dir.join("downloads");
        std::fs::create_dir_all(&downloads).unwrap();
        let shown: Arc<Mutex<Vec<PathBuf>>> = Arc::default();
        let (dl, record) = (downloads.clone(), shown.clone());
        let system = System {
            downloads: Arc::new(move || Some(dl.clone())),
            reveal: Arc::new(move |p: &Path| record.lock().unwrap().push(p.to_path_buf())),
            http: Arc::new(|_: &HttpJob, _: &dyn Fn() -> bool| None),
        };
        let mut p = Plugins::with_system(Box::new(mock::MockRuntime::new()), quiet(), system);
        assert!(p.open_row(0, "mock").is_some());
        p.settle();
        let enabled = |p: &Plugins, id: &str| matches!(p.panel_scene().unwrap().tree.find(id).map(|n| &n.kind), Some(Kind::Button { enabled: true, .. }));
        assert!(!enabled(&p, "write") && !enabled(&p, "reveal"), "nothing dropped, nothing written yet");
        let png = dir.join("one.png");
        let mut bytes = Vec::new();
        image_png(&mut bytes);
        std::fs::write(&png, &bytes).unwrap();
        p.panel_event(PanelEvent::Dropped { id: "drop".into(), paths: vec![png] });
        p.settle();
        assert!(enabled(&p, "write"));
        p.panel_event(PanelEvent::Component(pui::Event::Clicked { id: "write".into() }));
        p.settle();
        let written = dir.join(mock::WRITE_NAME);
        assert!(written.is_file(), "beside the dropped file");
        assert!(std::fs::read_dir(&downloads).unwrap().next().is_none(), "not in Downloads");
        assert!(enabled(&p, "reveal"));
        assert_eq!(p.panel_scene().unwrap().notice.map(|n| n.text), Some(format!("已写出 {}", mock::WRITE_NAME)));
        p.panel_event(PanelEvent::Component(pui::Event::Clicked { id: "reveal".into() }));
        p.settle();
        assert_eq!(*shown.lock().unwrap(), vec![written.clone()]);
        // A second write takes the next name; the first stays.
        p.panel_event(PanelEvent::Component(pui::Event::Clicked { id: "write".into() }));
        p.settle();
        assert!(dir.join("回声 (1).txt").is_file());
        p.close();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The installed plug-ins: each folder's checked manifest, its id the folder's name, its module there, none
    /// switched off; the others are left out (one whose module is missing among them, as the store shows it).
    #[test]
    fn the_installed_plugins_are_read_from_the_data_folder() {
        let data = temp_dir("installed");
        let root = data.join("plugins");
        let manifest = |id: &str, extra: &str| format!(r#"{{"api":1,"id":"{id}","name":"N","version":"0.1.0","author":"t","keywords":["{id}"],"entry":"p.wasm"{extra}}}"#);
        for (folder, text) in [("ok", manifest("ok", r#","icon":"icon.png""#)), ("named", manifest("other", "")), ("off", manifest("off", "")), ("bad", "{".to_string())] {
            std::fs::create_dir_all(root.join(folder)).unwrap();
            std::fs::write(root.join(folder).join("plugin.json"), text).unwrap();
        }
        let mut icon = Vec::new();
        image_png(&mut icon);
        std::fs::write(root.join("ok").join("icon.png"), &icon).unwrap();
        for folder in ["ok", "named", "off"] {
            std::fs::write(root.join(folder).join("p.wasm"), b"\0asm\x01\0\0\0").unwrap();
        }
        let gone = root.join("gone");
        std::fs::create_dir_all(&gone).unwrap();
        std::fs::write(gone.join("plugin.json"), manifest("gone", "")).unwrap();
        std::fs::write(root.join("stray.json"), "{}").unwrap();
        std::fs::write(root.join(DISABLED_FILE), "  off \n\n").unwrap();
        let installed = Installed::scan(&data, Limits::default());
        assert_eq!(installed.plugins().iter().map(|p| p.id.as_str()).collect::<Vec<_>>(), ["ok"]);
        assert_eq!(installed.icon("ok"), Some(icon));
        assert!(installed.opener("ok").is_some() && installed.opener("off").is_none());
        assert_eq!(read_switched_off(&root), Ok(BTreeSet::from(["off".to_string()])));
        assert!(Installed::scan(&data.join("none"), Limits::default()).plugins().is_empty(), "no plug-ins folder");
        let _ = std::fs::remove_dir_all(&data);
    }

    /// Round 2: a list of the plug-ins switched off that cannot be read (here, past its limit) leaves the last list
    /// read in force rather than switching every plug-in on; no file at all is no plug-in switched off.
    #[test]
    fn an_unreadable_switched_off_list_keeps_the_last_one() {
        let data = temp_dir("disabled");
        let root = data.join("plugins");
        std::fs::create_dir_all(&root).unwrap();
        let off = Disabled::default();
        assert_eq!(off.read(&root), BTreeSet::new(), "no file");
        std::fs::write(root.join(DISABLED_FILE), "a\nb\n").unwrap();
        assert_eq!(off.read(&root), BTreeSet::from(["a".to_string(), "b".to_string()]));
        std::fs::write(root.join(DISABLED_FILE), vec![b'x'; MAX_MANIFEST as usize + 1]).unwrap();
        assert!(read_switched_off(&root).is_err());
        assert_eq!(off.read(&root), BTreeSet::from(["a".to_string(), "b".to_string()]), "the last list read");
        std::fs::write(root.join(DISABLED_FILE), "c").unwrap();
        assert_eq!(off.read(&root), BTreeSet::from(["c".to_string()]));
        std::fs::remove_file(root.join(DISABLED_FILE)).unwrap();
        assert_eq!(off.read(&root), BTreeSet::new(), "removed: none switched off");
        let _ = std::fs::remove_dir_all(&data);
    }

    /// A plug-in module that spins in `ft_handle` from its first message, written byte by byte, installed in a data
    /// folder of the test's.
    fn spinning_plugin(name: &str) -> PathBuf {
        let data = temp_dir(name);
        let folder = data.join("plugins").join("spin");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("plugin.json"), r#"{"api":1,"id":"spin","name":"Spin","version":"0.1.0","author":"t","keywords":["spin"],"entry":"spin.wasm"}"#).unwrap();
        std::fs::write(folder.join("spin.wasm"), wasm::spinning()).unwrap();
        data
    }

    /// #61 through the real host: a module that spins past the time for one message is ended by the host, and the
    /// panel says so and stays.
    #[test]
    fn the_host_ends_a_spinning_plugin_and_the_panel_says_it_timed_out() {
        let data = spinning_plugin("spin-time");
        let limits = Limits { fuel_per_slice: 100_000, time_per_message: Duration::from_millis(300), ..Limits::default() };
        let mut p = Plugins::new(Box::new(Installed::scan(&data, limits)), quiet());
        assert!(p.open_row(0, "spin").is_some());
        assert!(!p.settle().closed);
        assert!(p.is_open());
        assert_eq!(p.panel_scene().unwrap().notice, Some(Notice { text: TIMED_OUT.into(), level: Level::Error }));
        threads_end(&p, Duration::from_secs(5));
        p.close();
        let _ = std::fs::remove_dir_all(&data);
    }

    /// #61 through the real host: closing the panel while the module spins (with the default two minutes for a
    /// message) stops it at once.
    #[test]
    fn closing_stops_a_spinning_plugin_in_the_host() {
        let data = spinning_plugin("spin-stop");
        let mut p = Plugins::new(Box::new(Installed::scan(&data, Limits { fuel_per_slice: 100_000, ..Limits::default() })), quiet());
        assert!(p.open_row(0, "spin").is_some());
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(p.alive.load(Ordering::Acquire), 1, "still spinning");
        p.close();
        let took = threads_end(&p, Duration::from_secs(10));
        assert!(took < Duration::from_secs(5), "{took:?}");
        let _ = std::fs::remove_dir_all(&data);
    }

    /// The test builds list the installed plug-ins and then the mock; an id listed already is not listed twice, and
    /// each opens from its own runtime.
    #[test]
    fn a_chain_lists_each_runtimes_plugins_once() {
        let data = spinning_plugin("chain");
        let chain = Chain::new(vec![Box::new(Installed::scan(&data, Limits::default())), Box::new(mock::MockRuntime::new()), Box::new(mock::MockRuntime::new())]);
        assert_eq!(chain.plugins().iter().map(|p| p.id.as_str()).collect::<Vec<_>>(), ["spin", mock::ID]);
        assert!(chain.opener("spin").is_some() && chain.opener(mock::ID).is_some() && chain.opener("none").is_none());
        let _ = std::fs::remove_dir_all(&data);
    }

    /// The system's HTTP as the program has it, but for an address of any kind: the tests' server is plain `http` on
    /// the loopback, which the session never lets a plug-in name. No Downloads folder, no Explorer.
    fn loopback_system() -> System {
        System {
            downloads: Arc::new(|| None),
            reveal: Arc::new(|_: &Path| {}),
            http: Arc::new(|job: &HttpJob, cancelled: &dyn Fn() -> bool| send_http(job, "FinalTools/0.0.0-test", cancelled)),
        }
    }

    /// A server of the test's own on 127.0.0.1: each connection's request (head and body) is read and kept, then
    /// `reply` answers on the stream.
    /// The requests a test's server read: each one's head and body.
    type Requests = Arc<Mutex<Vec<(String, Vec<u8>)>>>;

    fn local_server(reply: impl Fn(&str, &[u8], &mut std::net::TcpStream) + Send + Sync + 'static) -> (u16, Requests) {
        use std::io::Read as _;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a loopback port");
        let port = listener.local_addr().unwrap().port();
        let seen: Requests = Arc::default();
        let (kept, reply) = (seen.clone(), Arc::new(reply));
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let (kept, reply) = (kept.clone(), reply.clone());
                std::thread::spawn(move || {
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
                    let mut data = Vec::new();
                    let mut buf = [0u8; 4096];
                    let end = loop {
                        if let Some(i) = data.windows(4).position(|w| w == b"\r\n\r\n") {
                            break i + 4;
                        }
                        match stream.read(&mut buf) {
                            Ok(n) if n > 0 => data.extend_from_slice(&buf[..n]),
                            _ => return,
                        }
                    };
                    let head = String::from_utf8_lossy(&data[..end]).to_string();
                    let want: usize = head
                        .lines()
                        .find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse().unwrap_or(0)))
                        .unwrap_or(0);
                    let mut body = data[end..].to_vec();
                    while body.len() < want {
                        match stream.read(&mut buf) {
                            Ok(n) if n > 0 => body.extend_from_slice(&buf[..n]),
                            _ => break,
                        }
                    }
                    kept.lock().unwrap().push((head.clone(), body.clone()));
                    reply(&head, &body, &mut stream);
                });
            }
        });
        (port, seen)
    }

    fn http_action(request: u32, method: Method, port: u16, path: &str, body: &[u8]) -> Action {
        let url = format!("http://127.0.0.1:{port}{path}");
        let target = ft_plugin_core::url::parse(&url).unwrap();
        Action::Http { request: RequestId(request), method, url, target, headers: vec![Header { name: "X-Plugin".into(), value: "p".into() }], body: body.to_vec() }
    }

    /// #61: a plug-in's request goes out on the HTTP thread through the update module's WinHTTP, to a server of the
    /// test's own, and the answer (status, headers, body) reaches the plug-in; a redirect comes back as it is.
    #[test]
    fn a_request_goes_out_on_the_http_thread_and_its_answer_reaches_the_plugin() {
        use std::io::Write as _;
        let (port, seen) = local_server(|head, body, s| {
            let (status, extra, out): (&str, String, Vec<u8>) = if head.starts_with("GET /moved ") {
                ("302 Found", "Location: /elsewhere\r\n".into(), Vec::new())
            } else {
                ("200 OK", format!("X-Got: {}\r\n", body.len()), b"shrunk!".to_vec())
            };
            let _ = write!(s, "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n{extra}\r\n", out.len());
            let _ = s.write_all(&out);
        });
        let script: Script = Box::new(move |got, _| {
            Ok(match got {
                Got::Open => vec![ui(node("t", Kind::Text { text: "t".into(), style: TextStyle::Body }))],
                Got::Input(t) if t == "go" => vec![http_action(1, Method::Post, port, "/shrink?k=1", &[9u8; 70_000]), http_action(2, Method::Get, port, "/moved", &[])],
                _ => vec![],
            })
        });
        let (seen_by_plugin, files, pictures): (Seen, FileMap, Pictures) = Default::default();
        let mut p = Plugins::with_system(Box::new(Once(vec![plugin("p", &["p"])], RefCell::new(Some(script)), seen_by_plugin.clone(), files, pictures)), quiet(), loopback_system());
        assert!(p.open_row(0, "p go").is_some());
        p.settle();
        let answers: Vec<Got> = seen_by_plugin.lock().unwrap().iter().filter(|g| matches!(g, Got::Http { .. })).cloned().collect();
        assert_eq!(answers.len(), 2, "both answered: {answers:?}");
        match &answers[0] {
            Got::Http { request, outcome: HttpOutcome::Response { status: 200, headers }, len: 7 } => {
                assert_eq!(*request, RequestId(1));
                assert!(headers.iter().any(|h| h.name == "X-Got" && h.value == "70000"), "{headers:?}");
            }
            other => panic!("the first answer: {other:?}"),
        }
        match &answers[1] {
            Got::Http { request, outcome: HttpOutcome::Response { status: 302, headers }, len: 0 } => {
                assert_eq!(*request, RequestId(2));
                assert!(headers.iter().any(|h| h.name.eq_ignore_ascii_case("location") && h.value == "/elsewhere"));
            }
            other => panic!("the redirect: {other:?}"),
        }
        let seen = seen.lock().unwrap().clone();
        assert_eq!(seen.len(), 2, "the redirect was not followed");
        assert!(seen[0].0.starts_with("POST /shrink?k=1 HTTP/1.1") && seen[0].0.contains("X-Plugin: p"), "{}", seen[0].0);
        assert_eq!(seen[0].1.len(), 70_000);
        assert!(p.open.as_ref().unwrap().pieces(Hold::Send) == 0 && p.open.as_ref().unwrap().count(Hold::Send) == 0, "the count comes off");
        p.close();
    }

    /// #61: the program's own system refuses an address that is not `https` (the session let none through; this is
    /// the second look) without a connection.
    #[test]
    fn the_program_refuses_a_request_that_is_not_https() {
        let job = HttpJob { method: Method::Get, target: ft_plugin_core::url::parse("http://127.0.0.1:9/").unwrap(), headers: vec![], body: vec![] };
        assert_eq!((System::real().http)(&job, &|| false), Some((HttpOutcome::Refused, Vec::new())));
    }

    /// #61: closing the panel cancels its request on the way: the body stops being read, and nothing is answered.
    #[test]
    fn closing_the_panel_cancels_its_request() {
        use std::io::Write as _;
        let sent = Arc::new(AtomicUsize::new(0));
        let (began_tx, began) = mpsc::channel::<()>();
        let began_tx = Mutex::new(began_tx);
        let counted = sent.clone();
        let total = 64 * 1024 * 200;
        let (port, _) = local_server(move |_, _, s| {
            if write!(s, "HTTP/1.1 200 OK\r\nContent-Length: {total}\r\nConnection: close\r\n\r\n").is_err() {
                return;
            }
            let chunk = vec![0u8; 64 * 1024];
            for i in 0..200 {
                if s.write_all(&chunk).and_then(|_| s.flush()).is_err() {
                    return;
                }
                counted.fetch_add(chunk.len(), Ordering::SeqCst);
                if i == 0 {
                    let _ = began_tx.lock().unwrap().send(());
                }
                std::thread::sleep(Duration::from_millis(25));
            }
        });
        let script: Script = Box::new(move |got, _| {
            Ok(match got {
                Got::Open => vec![ui(node("t", Kind::Text { text: "t".into(), style: TextStyle::Body })), http_action(1, Method::Get, port, "/slow", &[])],
                _ => vec![],
            })
        });
        let (seen_by_plugin, files, pictures): (Seen, FileMap, Pictures) = Default::default();
        let mut p = Plugins::with_system(Box::new(Once(vec![plugin("p", &["p"])], RefCell::new(Some(script)), seen_by_plugin.clone(), files, pictures)), quiet(), loopback_system());
        assert!(p.open_row(0, "p").is_some());
        answered(&mut p);
        began.recv_timeout(Duration::from_secs(20)).expect("the answer began");
        p.close();
        let t = Instant::now();
        p.settle();
        assert!(t.elapsed() < Duration::from_secs(5), "the request ended within a round or two: {:?}", t.elapsed());
        std::thread::sleep(Duration::from_millis(500));
        assert!(sent.load(Ordering::SeqCst) < total, "the server could not send it all: {}", sent.load(Ordering::SeqCst));
        assert!(!seen_by_plugin.lock().unwrap().iter().any(|g| matches!(g, Got::Http { .. })), "nothing answered to a closed panel");
    }

    /// #61: requests on their way are bounded: one past the limit is answered `unreachable` at once, and the others
    /// are answered when the system's HTTP comes back.
    #[test]
    fn requests_on_their_way_are_bounded() {
        let release = Arc::new(AtomicBool::new(false));
        let held = release.clone();
        let system = System {
            downloads: Arc::new(|| None),
            reveal: Arc::new(|_: &Path| {}),
            http: Arc::new(move |_: &HttpJob, _: &dyn Fn() -> bool| {
                while !held.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Some((HttpOutcome::Response { status: 204, headers: vec![] }, Vec::new()))
            }),
        };
        let script: Script = Box::new(move |got, _| {
            Ok(match got {
                Got::Open => vec![ui(node("t", Kind::Text { text: "t".into(), style: TextStyle::Body }))],
                Got::Input(t) if t == "many" => (1..=MAX_REQUESTS as u32 + 1).map(|r| http_action(r, Method::Get, 9, "/", &[])).collect(),
                _ => vec![],
            })
        });
        let (seen_by_plugin, files, pictures): (Seen, FileMap, Pictures) = Default::default();
        let mut p = Plugins::with_system(Box::new(Once(vec![plugin("p", &["p"])], RefCell::new(Some(script)), seen_by_plugin.clone(), files, pictures)), quiet(), system);
        assert!(p.open_row(0, "p many").is_some());
        answered(&mut p);
        let http = |s: &Seen| s.lock().unwrap().iter().filter_map(|g| if let Got::Http { request, outcome, .. } = g { Some((request.0, outcome.clone())) } else { None }).collect::<Vec<_>>();
        assert_eq!(http(&seen_by_plugin), [(MAX_REQUESTS as u32 + 1, HttpOutcome::Unreachable)], "the one past the limit, at once");
        release.store(true, Ordering::SeqCst);
        p.settle();
        assert_eq!(http(&seen_by_plugin).len(), MAX_REQUESTS + 1);
        p.close();
    }

    fn install(data: &Path, id: &str) {
        let folder = data.join("plugins").join(id);
        std::fs::create_dir_all(&folder).unwrap();
        let text = format!(r#"{{"api":1,"id":"{id}","name":"{id} 插件","version":"0.1.0","author":"t","keywords":["{id}"],"entry":"spin.wasm"}}"#);
        std::fs::write(folder.join("plugin.json"), text).unwrap();
        std::fs::write(folder.join("spin.wasm"), wasm::spinning()).unwrap();
    }

    /// Takes results until the rescan's comes (a stopped plug-in's last word may come first); its outcome.
    fn rescanned(p: &mut Plugins) -> Outcome {
        loop {
            let out = one(p);
            if out.rows_changed {
                return out;
            }
        }
    }

    fn scan_of(data: &Path, limits: Limits) -> Scan {
        let data = data.to_path_buf();
        Arc::new(move || Box::new(Installed::scan(&data, limits)) as Box<dyn Runtime>)
    }

    /// #61: a plug-in installed after the start shows in the input window's rows once the plug-ins are read again,
    /// with no restart; switched off (`disabled.txt`) and read again, its row goes; removed, it stays gone.
    #[test]
    fn a_rescan_brings_a_newly_installed_plugin_into_the_rows() {
        let data = temp_dir("rescan");
        install(&data, "first");
        let mut p = Plugins::scanned_with(scan_of(&data, Limits::default()), quiet(), loopback_system());
        assert_eq!(p.matches("echo"), []);
        install(&data, "echo");
        assert_eq!(p.matches("echo"), [], "not before the rescan");
        assert!(p.rescan());
        assert!(rescanned(&mut p).rows_changed);
        assert_eq!(p.matches("ech").len(), 1);
        let row_names = |p: &Plugins, text: &str| {
            p.lines(text, MAX_ROWS)
                .into_iter()
                .filter_map(|l| if let SceneLine::Row { name, .. } = l { Some(name.text) } else { None })
                .collect::<Vec<_>>()
        };
        assert_eq!(row_names(&p, "echo"), ["echo 插件"], "its row in the input window");
        p.text_changed("echo");
        assert_eq!(p.selected(), Some(0), "its exact keyword selects it");

        std::fs::write(data.join("plugins").join(DISABLED_FILE), "echo
").unwrap();
        assert!(p.rescan());
        let out = rescanned(&mut p);
        assert!(out.rows_changed && !out.closed);
        assert_eq!(row_names(&p, "echo"), Vec::<String>::new(), "switched off");
        assert_eq!(p.selected(), None);
        assert_eq!(row_names(&p, "first"), ["first 插件"]);

        std::fs::remove_file(data.join("plugins").join(DISABLED_FILE)).unwrap();
        std::fs::remove_dir_all(data.join("plugins").join("echo")).unwrap();
        assert!(p.rescan());
        rescanned(&mut p);
        assert_eq!(row_names(&p, "echo"), Vec::<String>::new(), "removed");
        assert!(!Plugins::new(Box::new(mock::MockRuntime::new()), quiet()).rescan(), "a fixed list is not read again");
        let _ = std::fs::remove_dir_all(&data);
    }

    /// #61: a plug-in switched off or removed while its panel is open: the panel closes and the plug-in is stopped
    /// (this one spins in the host); another plug-in's open panel stays through a rescan.
    #[test]
    fn a_plugin_switched_off_while_its_panel_is_open_is_stopped() {
        let data = temp_dir("rescan-open");
        install(&data, "spin");
        install(&data, "stay");
        let mut p = Plugins::scanned_with(scan_of(&data, Limits { fuel_per_slice: 100_000, ..Limits::default() }), quiet(), loopback_system());
        assert!(p.open_row(0, "stay").is_some());
        std::thread::sleep(Duration::from_millis(200));
        install(&data, "new");
        assert!(p.rescan());
        let out = rescanned(&mut p);
        assert!(out.rows_changed && !out.closed, "another plug-in's change leaves the panel");
        assert_eq!(p.open_plugin().map(|q| q.id.as_str()), Some("stay"), "the open one found again in the new list");
        p.close();
        threads_end(&p, Duration::from_secs(10));

        assert!(p.open_row(0, "spin").is_some());
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(p.alive.load(Ordering::Acquire), 1, "spinning");
        std::fs::write(data.join("plugins").join(DISABLED_FILE), "spin
").unwrap();
        assert!(p.rescan());
        let out = rescanned(&mut p);
        assert!(out.closed && out.rows_changed);
        assert!(!p.is_open());
        let took = threads_end(&p, Duration::from_secs(10));
        assert!(took < Duration::from_secs(5), "stopped at once: {took:?}");
        let _ = std::fs::remove_dir_all(&data);
    }

    // The store's steps (#60) and the input window: each step that changes the installed plug-ins tells the window,
    // which reads them again; no restart.

    /// The store's state over the data folder `data`, as its start leaves it (no network, nothing fetched).
    fn store_over(data: &Path) {
        let live = Live {
            releases: None,
            user_agent: "FinalTools/0.0.0".into(),
            key: None,
            plugins_dir: ft_plugin_store::install::folder(data),
            record_file: data.join(record::FILE),
            record: Record::default(),
            record_known: true,
            record_unsaved: false,
            found: Vec::new(),
            disabled: Some(Vec::new()),
            index: None,
            index_failed: None,
            job: None,
            line: String::new(),
            hwnd: 0,
            mailbox: Arc::new(Mutex::new(Vec::new())),
            worker: None,
            job_stop: Arc::new(AtomicBool::new(false)),
            cancel: Arc::new(AtomicBool::new(false)),
        };
        LIVE.with(|l| *l.borrow_mut() = Some(live));
        rescan();
    }

    /// A verified package of plug-in `id` at `version`, named `name`, whose module spins in `ft_handle`.
    fn spinning_package(id: &str, version: &str, name: &str) -> Package {
        let text = format!(r#"{{"api":1,"id":"{id}","name":"{name}","version":"{version}","author":"t","keywords":["{id}"],"entry":"spin.wasm"}}"#);
        let bytes = ft_plugin_store::zip::write(&[("plugin.json", text.as_bytes()), ("spin.wasm", &wasm::spinning())], true);
        package::read(&bytes).unwrap()
    }

    /// How often the store told the input window on this thread.
    fn told() -> usize {
        INSTALLED_CHANGED.with(|c| c.get())
    }

    /// The window's part once the store told it (it must have, since `before`): the plug-ins read again, as the
    /// window does on `plugins_changed`; the outcome of taking the new list.
    fn window_follows(p: &mut Plugins, before: usize) -> Outcome {
        assert!(told() > before, "the store told the input window");
        assert!(p.rescan());
        rescanned(p)
    }

    /// The names on the input window's plug-in rows for `text`.
    fn row_names(p: &Plugins, text: &str) -> Vec<String> {
        p.lines(text, MAX_ROWS).into_iter().filter_map(|l| if let SceneLine::Row { name, .. } = l { Some(name.text) } else { None }).collect()
    }

    /// The plug-ins as the app reads them (the list of the ones switched off kept between reads), with a small fuel
    /// slice so a spinning plug-in is stopped at once.
    fn app_scan(data: &Path) -> Scan {
        let (data, off) = (data.to_path_buf(), Arc::new(Disabled::default()));
        Arc::new(move || Box::new(Installed::scan_with(&data, Limits { fuel_per_slice: 100_000, ..Limits::default() }, &off)) as Box<dyn Runtime>)
    }

    /// #60 wiring: a plug-in the store installed shows in the input window's rows, with no restart.
    #[test]
    fn a_plugin_the_store_installs_gets_its_row_without_a_restart() {
        let data = temp_dir("store-install");
        store_over(&data);
        let mut p = Plugins::scanned_with(app_scan(&data), quiet(), loopback_system());
        assert_eq!(row_names(&p, "echo"), Vec::<String>::new());
        let before = told();
        install_package(&spinning_package("echo", "0.1.0", "Echo"), "Echo");
        assert!(data.join("plugins").join("echo").join("plugin.json").exists());
        let out = window_follows(&mut p, before);
        assert!(out.rows_changed && !out.closed);
        assert_eq!(row_names(&p, "ech"), ["Echo"]);
        LIVE.with(|l| *l.borrow_mut() = None);
        let _ = std::fs::remove_dir_all(&data);
    }

    /// #60 wiring: 停用 on the 已安装 page takes the row away and, the plug-in's panel being open, closes it with the
    /// plug-in (spinning in the host) stopped at once; 启用 brings the row back; 移除 while its panel is open does the
    /// same as 停用, and the row stays gone.
    #[test]
    fn a_plugin_the_store_switches_off_or_removes_loses_its_row_and_its_open_panel() {
        let data = temp_dir("store-off");
        store_over(&data);
        install_package(&spinning_package("spin", "0.1.0", "Spin"), "Spin");
        let mut p = Plugins::scanned_with(app_scan(&data), quiet(), loopback_system());
        assert_eq!(row_names(&p, "spin"), ["Spin"]);

        assert!(p.open_row(0, "spin").is_some());
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(p.alive.load(Ordering::Acquire), 1, "spinning");
        let before = told();
        act(PluginsAct::Enable("spin".into(), false));
        let out = window_follows(&mut p, before);
        assert!(out.closed && out.rows_changed, "{out:?}");
        assert!(!p.is_open());
        assert!(threads_end(&p, Duration::from_secs(10)) < Duration::from_secs(5), "stopped at once");
        assert_eq!(row_names(&p, "spin"), Vec::<String>::new(), "switched off");

        let before = told();
        act(PluginsAct::Enable("spin".into(), true));
        window_follows(&mut p, before);
        assert_eq!(row_names(&p, "spin"), ["Spin"], "switched on again");

        assert!(p.open_row(0, "spin").is_some());
        std::thread::sleep(Duration::from_millis(300));
        let before = told();
        act(PluginsAct::Remove("spin".into()));
        let out = window_follows(&mut p, before);
        assert!(out.closed && out.rows_changed, "{out:?}");
        assert!(threads_end(&p, Duration::from_secs(10)) < Duration::from_secs(5), "stopped at once");
        assert_eq!(row_names(&p, "spin"), Vec::<String>::new(), "removed");
        LIVE.with(|l| *l.borrow_mut() = None);
        let _ = std::fs::remove_dir_all(&data);
    }

    /// #60 wiring: 更新 of the plug-in whose panel is open stops it and closes the panel (the old module does not run
    /// on); the row is the new version's, and the next open starts the new one.
    #[test]
    fn a_plugin_the_store_updates_stops_its_open_panel_and_its_row_is_the_new_version() {
        let data = temp_dir("store-update");
        store_over(&data);
        install_package(&spinning_package("spin", "0.1.0", "Spin 1"), "Spin 1");
        let mut p = Plugins::scanned_with(app_scan(&data), quiet(), loopback_system());
        assert!(p.open_row(0, "spin").is_some());
        std::thread::sleep(Duration::from_millis(300));
        let before = told();
        install_package(&spinning_package("spin", "0.2.0", "Spin 2"), "Spin 2");
        let out = window_follows(&mut p, before);
        assert!(out.closed && out.rows_changed, "{out:?}");
        assert!(threads_end(&p, Duration::from_secs(10)) < Duration::from_secs(5), "the old one stopped at once");
        assert_eq!(row_names(&p, "spin"), ["Spin 2"]);
        assert_eq!(p.runtime.plugins().iter().find(|q| q.id == "spin").map(|q| q.version.to_string()), Some("0.2.0".to_string()));
        assert!(p.open_row(0, "spin").is_some(), "the new version opens");
        assert_eq!(p.open_plugin().map(|q| q.name.clone()), Some("Spin 2".to_string()));
        p.close();
        threads_end(&p, Duration::from_secs(10));
        LIVE.with(|l| *l.borrow_mut() = None);
        let _ = std::fs::remove_dir_all(&data);
    }

    /// #60 wiring: a folder the 已安装 page shows as one that does not load (`BrokenNow`: here its module is missing)
    /// has no row; the others do.
    #[test]
    fn a_folder_the_store_shows_as_broken_has_no_row() {
        let data = temp_dir("store-broken");
        store_over(&data);
        install_package(&spinning_package("fine", "0.1.0", "Fine"), "Fine");
        let broken = data.join("plugins").join("broken");
        std::fs::create_dir_all(&broken).unwrap();
        std::fs::write(broken.join("plugin.json"), r#"{"api":1,"id":"broken","name":"Broken","version":"0.1.0","author":"t","keywords":["broken"],"entry":"gone.wasm"}"#).unwrap();
        rescan();
        let shown_broken: Vec<String> = with_live(|l| installed_now(l).1.into_iter().map(|b| b.id).collect()).unwrap();
        assert_eq!(shown_broken, ["broken"], "the page shows it as one that does not load");
        let p = Plugins::scanned_with(app_scan(&data), quiet(), loopback_system());
        assert_eq!(row_names(&p, "broken"), Vec::<String>::new());
        assert_eq!(row_names(&p, "fine"), ["Fine"]);
        LIVE.with(|l| *l.borrow_mut() = None);
        let _ = std::fs::remove_dir_all(&data);
    }

    /// #60 wiring: keywords saved on the 已安装 page are the row's keywords; the plug-in's open panel stays through
    /// the change (it is the same plug-in); 恢复默认关键字 brings the manifest's back.
    #[test]
    fn keywords_saved_on_the_installed_page_are_the_rows_keywords() {
        let data = temp_dir("store-keywords");
        store_over(&data);
        install_package(&spinning_package("kw", "0.1.0", "Kw"), "Kw");
        let mut p = Plugins::scanned_with(app_scan(&data), quiet(), loopback_system());
        assert!(p.open_row(0, "kw").is_some());
        let before = told();
        act(PluginsAct::Keywords("kw".into(), Some(vec!["zz".into(), "图".into()])));
        let out = window_follows(&mut p, before);
        assert!(out.rows_changed && !out.closed, "the same plug-in: its panel stays");
        assert_eq!(p.open_plugin().map(|q| q.id.as_str()), Some("kw"));
        p.close();
        threads_end(&p, Duration::from_secs(10));
        assert_eq!(row_names(&p, "zz"), ["Kw"]);
        assert_eq!(row_names(&p, "图"), ["Kw"]);
        assert_eq!(p.matches("kw")[0].on, MatchOn::Name, "still searchable by name after replacing the keyword");

        let before = told();
        act(PluginsAct::Keywords("kw".into(), None));
        window_follows(&mut p, before);
        assert_eq!(row_names(&p, "kw"), ["Kw"]);
        assert_eq!(row_names(&p, "zz"), Vec::<String>::new());
        LIVE.with(|l| *l.borrow_mut() = None);
        let _ = std::fs::remove_dir_all(&data);
    }

    // #61 review on #60: the store withdraws a plug-in from the input window before it changes the plug-in's files,
    // on the window's thread; the rows come back only with a list read after the change.

    /// Each withdraw the window was told of: the id, its outcome, how long the plug-in's threads took to end, and what
    /// was on disk then.
    type Withdrawals = Rc<RefCell<Vec<(String, Outcome, Duration, String)>>>;

    /// The input window's part in the store's steps, as the window does it: `withdraw` on `p`, the plug-in's threads
    /// waited for when they run on threads (they end at once, or the test fails), and what was on disk at that
    /// moment, by `on_disk`.
    fn window_withdraws(p: &Rc<RefCell<Plugins>>, on_disk: impl Fn() -> String + 'static) -> Withdrawals {
        let seen: Withdrawals = Rc::default();
        let (p, into) = (p.clone(), seen.clone());
        WITHDRAW.with(|w| {
            *w.borrow_mut() = Some(Box::new(move |id: &str| {
                let out = p.borrow_mut().withdraw(id);
                let threads = matches!(p.borrow().runner, Runner::Threads);
                let ended = if threads { threads_end(&p.borrow(), Duration::from_secs(10)) } else { Duration::ZERO };
                into.borrow_mut().push((id.to_string(), out, ended, on_disk()));
            }))
        });
        seen
    }

    fn no_withdraw() {
        WITHDRAW.with(|w| *w.borrow_mut() = None);
    }

    /// #61 review, item 1: 更新 of the plug-in whose panel is open stops it before the files are replaced: when the
    /// window is told, the panel closes, the plug-in (spinning in the host) has stopped, and the files on disk are
    /// still the old version's.
    #[test]
    fn the_store_stops_an_open_panel_before_it_replaces_the_files() {
        let data = temp_dir("store-before");
        store_over(&data);
        install_package(&spinning_package("spin", "0.1.0", "Spin 1"), "Spin 1");
        let p = Rc::new(RefCell::new(Plugins::scanned_with(app_scan(&data), quiet(), loopback_system())));
        assert!(p.borrow_mut().open_row(0, "spin").is_some());
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(p.borrow().alive.load(Ordering::Acquire), 1, "spinning");
        let manifest = data.join("plugins").join("spin").join("plugin.json");
        let seen = window_withdraws(&p, move || std::fs::read_to_string(&manifest).unwrap_or_default());
        install_package(&spinning_package("spin", "0.2.0", "Spin 2"), "Spin 2");
        no_withdraw();
        let seen = seen.borrow();
        assert_eq!(seen.len(), 1, "told once");
        let (id, out, ended, on_disk) = &seen[0];
        assert_eq!(id, "spin");
        assert!(out.closed && out.rows_changed, "{out:?}");
        assert!(*ended < Duration::from_secs(5), "stopped at once");
        assert!(on_disk.contains("\"0.1.0\"") && !on_disk.contains("\"0.2.0\""), "the files were still the old version's: {on_disk}");
        assert!(!p.borrow().is_open());
        assert!(std::fs::read_to_string(data.join("plugins").join("spin").join("plugin.json")).unwrap().contains("\"0.2.0\""), "then replaced");
        LIVE.with(|l| *l.borrow_mut() = None);
        let _ = std::fs::remove_dir_all(&data);
    }

    /// #61 review, item 1: between the store's change and the list read after it, the plug-in's row is not shown and
    /// does not open, neither from the typed text (Enter) nor by its place in the list as it was read; a list read by
    /// a rescan started before the change does not bring it back; the list read after it does, and opens the new
    /// version with its own manifest.
    #[test]
    fn between_the_change_and_the_new_list_the_old_row_does_not_open() {
        let data = temp_dir("store-between");
        store_over(&data);
        install_package(&spinning_package("spin", "0.1.0", "Spin 1"), "Spin 1");
        let p = Rc::new(RefCell::new(Plugins::scanned_with(app_scan(&data), quiet(), loopback_system())));
        assert_eq!(row_names(&p.borrow(), "spin"), ["Spin 1"]);
        // A rescan already on its way when the store starts.
        assert!(p.borrow_mut().rescan());
        let _seen = window_withdraws(&p, String::new);
        let before = told();
        install_package(&spinning_package("spin", "0.2.0", "Spin 2"), "Spin 2");
        no_withdraw();
        assert_eq!(row_names(&p.borrow(), "spin"), Vec::<String>::new(), "withheld");
        assert!(p.borrow_mut().open_row(0, "spin").is_none(), "Enter opens nothing");
        assert!(!p.borrow_mut().open_index(0, ""), "nor does its place in the list as it was read");
        assert!(!p.borrow().is_open());
        // The rescan started before the change: its list does not end the withholding.
        rescanned(&mut p.borrow_mut());
        assert_eq!(row_names(&p.borrow(), "spin"), Vec::<String>::new(), "a list read before the change");
        // The window follows the store: the list read after the change.
        window_follows(&mut p.borrow_mut(), before);
        assert_eq!(row_names(&p.borrow(), "spin"), ["Spin 2"]);
        assert!(p.borrow_mut().open_row(0, "spin").is_some());
        assert_eq!(p.borrow().open_plugin().map(|q| q.version.to_string()), Some("0.2.0".to_string()));
        p.borrow_mut().close();
        threads_end(&p.borrow(), Duration::from_secs(10));
        LIVE.with(|l| *l.borrow_mut() = None);
        let _ = std::fs::remove_dir_all(&data);
    }

    /// A runtime that tells how each opener it gave out ended.
    struct Watched(Box<dyn Runtime>, Arc<Mutex<Vec<&'static str>>>);

    impl Runtime for Watched {
        fn plugins(&self) -> &[Plugin] {
            self.0.plugins()
        }
        fn icon(&self, id: &str) -> Option<Vec<u8>> {
            self.0.icon(id)
        }
        fn opener(&self, id: &str) -> Option<Opener> {
            let inner = self.0.opener(id)?;
            let seen = self.1.clone();
            Some(Box::new(move |stop: Stop| {
                let r = inner(stop);
                seen.lock().unwrap().push(match &r {
                    Ok(_) => "opened",
                    Err(Fault::Trap(Trap::Cancelled)) => "cancelled",
                    Err(_) => "failed",
                });
                r
            }))
        }
    }

    /// #61 review, item 1: an opener on its way (the plug-in's loop not yet run) when the store changes the files
    /// opens nothing afterwards: the withdraw ended its generation before the change, so the loop does not run it at
    /// all and ends, and the old manifest never meets the new module.
    #[test]
    fn an_opener_on_its_way_when_the_store_changes_the_files_opens_nothing() {
        let data = temp_dir("store-opener");
        store_over(&data);
        install_package(&spinning_package("spin", "0.1.0", "Spin 1"), "Spin 1");
        let seen: Arc<Mutex<Vec<&'static str>>> = Arc::default();
        let installed = Installed::scan_with(&data, Limits { fuel_per_slice: 100_000, ..Limits::default() }, &Disabled::default());
        let (p, tasks) = Plugins::stepped(Box::new(Watched(Box::new(installed), seen.clone())), System::real(), None);
        let p = Rc::new(RefCell::new(p));
        assert!(p.borrow_mut().open_row(0, "spin").is_some());
        assert!(seen.lock().unwrap().is_empty(), "the opener has not run");
        let told_window = window_withdraws(&p, String::new);
        install_package(&spinning_package("spin", "0.2.0", "Spin 2"), "Spin 2");
        no_withdraw();
        assert!(told_window.borrow()[0].1.closed);
        assert!(!p.borrow().is_open());
        run_dry(&mut p.borrow_mut(), &tasks, &mut |_, _| {});
        assert_eq!(*seen.lock().unwrap(), Vec::<&str>::new(), "the opener was not run after the change");
        assert!(tasks.borrow().is_empty(), "the plug-in's loop ended");
        assert!(!p.borrow().is_open());
        LIVE.with(|l| *l.borrow_mut() = None);
        let _ = std::fs::remove_dir_all(&data);
    }

    /// #61 review, item 1: 停用 and 移除 withdraw the plug-in before they change anything on disk (停用 with its
    /// panel open: stopped at once, while `disabled.txt` does not list it yet; 移除: while its folder is still
    /// there); 启用 changes nothing that runs, and withdraws nothing.
    #[test]
    fn switching_off_and_removing_withdraw_before_they_change_the_disk() {
        let data = temp_dir("store-off-first");
        store_over(&data);
        install_package(&spinning_package("spin", "0.1.0", "Spin"), "Spin");
        let p = Rc::new(RefCell::new(Plugins::scanned_with(app_scan(&data), quiet(), loopback_system())));
        assert!(p.borrow_mut().open_row(0, "spin").is_some());
        std::thread::sleep(Duration::from_millis(300));
        let (list, folder) = (data.join("plugins").join(install::DISABLED), data.join("plugins").join("spin"));
        let seen = window_withdraws(&p, move || format!("listed:{} folder:{}", std::fs::read_to_string(&list).unwrap_or_default().lines().any(|l| l == "spin"), folder.is_dir()));
        act(PluginsAct::Enable("spin".into(), false));
        act(PluginsAct::Enable("spin".into(), true));
        act(PluginsAct::Remove("spin".into()));
        no_withdraw();
        let seen = seen.borrow();
        let said: Vec<(&str, bool, &str)> = seen.iter().map(|(id, out, _, disk)| (id.as_str(), out.closed, disk.as_str())).collect();
        assert_eq!(said, [("spin", true, "listed:false folder:true"), ("spin", false, "listed:false folder:true")]);
        assert!(seen[0].2 < Duration::from_secs(5), "stopped at once");
        assert!(!data.join("plugins").join("spin").exists(), "then removed");
        LIVE.with(|l| *l.borrow_mut() = None);
        let _ = std::fs::remove_dir_all(&data);
    }

    /// #61 review, round 2: a plug-in whose panel was just closed, still in its `Close`'s grace (it spins there), is
    /// stopped at once when the store updates it, removes it or switches it off: when the window is told, before the
    /// change, its thread has ended (well within the grace) and the disk is still as it was.
    #[test]
    fn a_plugin_in_its_close_grace_is_stopped_before_the_store_changes_its_files() {
        for step in ["update", "remove", "off"] {
            let data = temp_dir(&format!("store-grace-{step}"));
            store_over(&data);
            install_package(&spinning_package("p", "0.1.0", "P"), "P");
            let mut h = scripted(Box::new(|m, ctx| match m {
                Got::Close => loop {
                    if ctx.stop.is_stopped() {
                        return Err(Fault::Trap(Trap::Cancelled));
                    }
                    std::thread::sleep(Duration::from_millis(5));
                },
                _ => Ok(vec![ui(node("r", Kind::Divider))]),
            }));
            assert!(h.p.open_row(0, "p").is_some());
            h.p.settle();
            h.p.close();
            let t = Instant::now();
            while h.seen.lock().unwrap().last() != Some(&Got::Close) {
                assert!(t.elapsed() < Duration::from_secs(5), "{step}: its close began");
                std::thread::sleep(Duration::from_millis(5));
            }
            let p = Rc::new(RefCell::new(h.p));
            let (manifest, list) = (data.join("plugins").join("p").join("plugin.json"), data.join("plugins").join(install::DISABLED));
            let seen = window_withdraws(&p, move || {
                let version = if std::fs::read_to_string(&manifest).unwrap_or_default().contains("\"0.1.0\"") { "0.1.0" } else { "other" };
                let listed = std::fs::read_to_string(&list).unwrap_or_default().lines().any(|l| l == "p");
                format!("version:{version} listed:{listed}")
            });
            match step {
                "update" => install_package(&spinning_package("p", "0.2.0", "P"), "P"),
                "remove" => {
                    act(PluginsAct::Remove("p".into()));
                }
                _ => {
                    act(PluginsAct::Enable("p".into(), false));
                }
            }
            no_withdraw();
            let seen = seen.borrow();
            assert_eq!(seen.len(), 1, "{step}: told once");
            let (id, out, ended, disk) = &seen[0];
            assert_eq!(id, "p");
            assert!(!out.closed, "{step}: no panel was open");
            assert!(*ended < Duration::from_secs(1), "{step}: stopped at once, not after the grace: {ended:?}");
            assert_eq!(disk, "version:0.1.0 listed:false", "{step}: before the change");
            LIVE.with(|l| *l.borrow_mut() = None);
            let _ = std::fs::remove_dir_all(&data);
        }
    }

    /// #61 review, round 2: a `Close` sent and not yet begun (the plug-in's loop not yet run) when the store withdraws
    /// the plug-in is not begun: the plug-in is never told `Close`, and its loop ends.
    #[test]
    fn a_close_not_yet_begun_when_the_store_withdraws_the_plugin_is_not_begun() {
        let (seen, files, pictures): (Seen, FileMap, Pictures) = Default::default();
        let script: Script = Box::new(|_, _| Ok(vec![ui(node("r", Kind::Divider))]));
        let runtime = Box::new(Once(vec![plugin("p", &["p"])], RefCell::new(Some(script)), seen.clone(), files, pictures));
        let (mut p, tasks) = Plugins::stepped(runtime, System::real(), None);
        assert!(p.open_row(0, "p").is_some());
        run_dry(&mut p, &tasks, &mut |_, _| {});
        p.close();
        assert_eq!(*seen.lock().unwrap(), [Got::Open], "the close waits for the plug-in's loop");
        p.withdraw("p");
        run_dry(&mut p, &tasks, &mut |_, _| {});
        assert_eq!(*seen.lock().unwrap(), [Got::Open], "never told Close");
        assert!(tasks.borrow().is_empty(), "the loop ended");
    }

    /// #61 review, round 2: a write the store refuses because it could not be read back says so on the page: 停用
    /// that would make `disabled.txt` longer than its limit shows 设置未保存。 and leaves the list and the plug-in as
    /// they were; settings that would make `plugins.json` longer than its limit show 插件设置未能写入文件。 and leave
    /// the file as it was.
    #[test]
    fn a_write_past_its_limit_is_refused_and_the_page_says_so() {
        let data = temp_dir("store-write-limit");
        store_over(&data);
        install_package(&spinning_package("p", "0.1.0", "P"), "P");
        let list = data.join("plugins").join(install::DISABLED);
        let full: String = (0..install::MAX_DISABLED / 64).map(|i| format!("x{i:062}\n")).collect();
        assert_eq!(full.len(), install::MAX_DISABLED);
        std::fs::write(&list, &full).unwrap();
        rescan();
        assert_eq!(act(PluginsAct::Enable("p".into(), false)).line, text::NOT_SAVED);
        assert_eq!(std::fs::read_to_string(&list).unwrap(), full, "the list as it was");
        assert_eq!(current().unwrap().installed.iter().find(|q| q.id == "p").and_then(|q| q.enabled), Some(true), "still on");

        let file = data.join(record::FILE);
        let kept = std::fs::read(&file).unwrap();
        let words: Vec<String> = (0..8).map(|k| format!("{k}{}", "w".repeat(30))).collect();
        with_live(|l| {
            for i in 0..5000 {
                l.record.plugins.insert(format!("q{i:060}"), record::Settings { keywords: Some(words.clone()), install: None });
            }
        });
        assert!(record::encode(&with_live(|l| l.record.clone()).unwrap()).len() > record::MAX_FILE);
        assert!(!save_record());
        assert!(current().unwrap().line.contains(text::RECORD_NOT_SAVED));
        assert_eq!(std::fs::read(&file).unwrap(), kept, "plugins.json as it was");
        LIVE.with(|l| *l.borrow_mut() = None);
        let _ = std::fs::remove_dir_all(&data);
    }

    /// #61 review (suggestion): keywords in `plugins.json` bound to the installation that do not pass the store's
    /// check (written by hand, or by another build) are not the row's keywords; the manifest's are.
    #[test]
    fn saved_keywords_that_do_not_pass_the_check_give_the_manifests() {
        let data = temp_dir("store-bad-keywords");
        store_over(&data);
        install_package(&spinning_package("kw", "0.1.0", "Kw"), "Kw");
        let mark = std::fs::read_to_string(data.join("plugins").join("kw").join(ft_plugin_store::install::MARK)).unwrap();
        for bad in [vec!["has space".to_string()], vec!["a".to_string(), "a".to_string()], Vec::new()] {
            let mut r = Record::default();
            r.plugins.insert("kw".into(), record::Settings { keywords: Some(bad.clone()), install: Some(mark.clone()) });
            std::fs::write(data.join(record::FILE), record::encode(&r)).unwrap();
            let p = Plugins::scanned_with(app_scan(&data), quiet(), loopback_system());
            assert_eq!(row_names(&p, "kw"), ["Kw"], "{bad:?}: the manifest's keyword");
        }
        LIVE.with(|l| *l.borrow_mut() = None);
        let _ = std::fs::remove_dir_all(&data);
    }

    // Round 2: the session's generation, and the property test of the interleavings.

    /// Gives one turn to the stepped loop at `i`; an ended loop is taken off the list.
    fn turn_at(tasks: &Rc<RefCell<Vec<Task>>>, i: usize) -> Turn {
        let mut task = tasks.borrow_mut().remove(i);
        let t = task();
        if t != Turn::Ended {
            let mut list = tasks.borrow_mut();
            let at = i.min(list.len());
            list.insert(at, task);
        }
        t
    }

    /// Turns every stepped loop and takes every result until nothing has anything left to do; `after` sees each
    /// result's outcome.
    fn run_dry(p: &mut Plugins, tasks: &Rc<RefCell<Vec<Task>>>, after: &mut dyn FnMut(&mut Plugins, Outcome)) {
        loop {
            let mut did = false;
            let mut i = 0;
            while i < tasks.borrow().len() {
                match turn_at(tasks, i) {
                    Turn::Did => {
                        did = true;
                        i += 1;
                    }
                    // Taken off the list: the next one is at the same place.
                    Turn::Ended => did = true,
                    Turn::Idle => i += 1,
                }
            }
            while let Ok(back) = p.results.try_recv() {
                did = true;
                let o = p.take(back);
                after(p, o);
            }
            if !did {
                return;
            }
        }
    }

    /// Round 2, item 7: a plug-in out of time (or stopped) ends its generation with it: the write, the 打开所在文件夹
    /// and the HTTP request its session asked for just before are not carried out, whether the window had handed
    /// them to the I/O and HTTP threads before the plug-in stopped or took them after, and what they held is let go.
    #[test]
    fn nothing_queued_is_carried_out_after_the_plugin_stops() {
        for timed in [true, false] {
            for window_first in [true, false] {
                let ran: Arc<Mutex<Vec<&'static str>>> = Arc::default();
                let (r1, r2, r3) = (ran.clone(), ran.clone(), ran.clone());
                let dir = temp_dir("gen-stop");
                let into = dir.clone();
                let system = System {
                    downloads: Arc::new(move || {
                        r1.lock().unwrap().push("write");
                        Some(into.clone())
                    }),
                    reveal: Arc::new(move |_: &Path| r2.lock().unwrap().push("reveal")),
                    http: Arc::new(move |_: &HttpJob, _: &dyn Fn() -> bool| {
                        r3.lock().unwrap().push("http");
                        Some((HttpOutcome::Unreachable, Vec::new()))
                    }),
                };
                let shown = dir.join("a.txt");
                let script: Script = Box::new(move |got, _| match got {
                    Got::Open => Ok(vec![ui(node(
                        "root",
                        Kind::Column { children: vec![node("go", Kind::Button { label: "go".into(), enabled: true }), node("spin", Kind::Button { label: "s".into(), enabled: true })] },
                    ))]),
                    Got::Event(pui::Event::Clicked { id }) if id == "go" => Ok(vec![
                        Action::Write { request: RequestId(1), name: "a.txt".into(), bytes: b"a".to_vec(), beside: None },
                        Action::Reveal { path: shown.clone() },
                        http_action(2, Method::Post, 9, "/", b"body"),
                    ]),
                    Got::Event(pui::Event::Clicked { id }) if id == "spin" => Err(Fault::Trap(if timed { Trap::Time } else { Trap::Cancelled })),
                    _ => Ok(vec![]),
                });
                let (seen, files, pictures): (Seen, FileMap, Pictures) = Default::default();
                let runtime = Box::new(Once(vec![plugin("p", &["p"])], RefCell::new(Some(script)), seen, files, pictures));
                let (mut p, tasks) = Plugins::stepped(runtime, system, None);
                assert!(p.open_row(0, "p").is_some());
                run_dry(&mut p, &tasks, &mut |_, _| {});
                assert!(p.open.as_ref().unwrap().tree.is_some());
                p.panel_event(PanelEvent::Component(pui::Event::Clicked { id: "go".into() }));
                p.panel_event(PanelEvent::Component(pui::Event::Clicked { id: "spin".into() }));
                assert_eq!(tasks.borrow().len(), 1, "only the plug-in's loop so far");
                assert_eq!(turn_at(&tasks, 0), Turn::Did, "go");
                if window_first {
                    // The window hands the write, the folder and the request on before the plug-in stops.
                    p.poll();
                    assert_eq!(p.pending, 3);
                    assert_eq!(turn_at(&tasks, 0), Turn::Ended, "spin: the plug-in stops");
                } else {
                    // The plug-in stops before the window took what go asked for.
                    assert_eq!(turn_at(&tasks, 0), Turn::Ended, "spin: the plug-in stops");
                    assert_eq!(p.live.load(Ordering::Acquire), 0, "its generation ended with it, before the window heard");
                }
                run_dry(&mut p, &tasks, &mut |_, _| {});
                assert_eq!(*ran.lock().unwrap(), Vec::<&str>::new(), "timed {timed}, window first {window_first}");
                let o = p.open.as_ref().unwrap();
                assert_eq!(o.notice.as_ref().unwrap().text, if timed { TIMED_OUT } else { CANCELLED });
                o.settled().unwrap();
                assert_eq!(p.pending, 0);
                assert!(!dir.join("a.txt").exists());
                p.close();
                let _ = std::fs::remove_dir_all(&dir);
            }
        }
    }

    /// #61 review P1: a plug-in that asks for 16 more reads for each answer while it takes its time cannot pile the
    /// answers up in the host: a read counts from when it is asked for until the session took its answer, so the
    /// reads on their way and the answers waiting for the session together stay within the limits, and one past
    /// them is answered `failed` (no bytes) at once.
    #[test]
    fn answers_waiting_for_the_plugin_count_until_it_takes_them() {
        let dir = temp_dir("pile");
        let file = dir.join("f.bin");
        std::fs::write(&file, vec![7u8; 4096]).unwrap();
        let mut next = 100u32;
        let mut h = scripted(Box::new(move |m, ctx| {
            let path = ctx.files[&FileId(1)].path.clone();
            let mut reads = |n: u32| {
                (0..n)
                    .map(|_| {
                        next += 1;
                        Action::Read { request: RequestId(next), file: FileId(1), path: path.clone() }
                    })
                    .collect::<Vec<_>>()
            };
            Ok(match m {
                Got::Open => vec![ui(node("r", Kind::Divider))],
                Got::Input(t) if t == "go" => reads(16),
                Got::File { .. } => {
                    std::thread::sleep(Duration::from_millis(5));
                    reads(16)
                }
                _ => vec![],
            })
        }));
        h.files.lock().unwrap().insert(FileId(1), Dropped { path: file.clone(), name: "f.bin".into(), size: 4096 });
        assert!(h.p.open_row(0, "p").is_some());
        h.p.settle();
        h.p.input("go");
        let t = Instant::now();
        let mut most = 0;
        while t.elapsed() < Duration::from_millis(600) {
            if let Ok(back) = h.p.results.recv_timeout(Duration::from_millis(20)) {
                h.p.take(back);
            }
            let o = h.p.open.as_ref().unwrap();
            o.books().unwrap();
            assert!(o.pieces(Hold::Read) <= MAX_READS && o.count(Hold::Read) <= MAX_READING && o.held() <= MAX_HELD);
            most = most.max(o.pieces(Hold::Read));
        }
        assert_eq!(most, MAX_READS, "the plug-in did reach the limit");
        let with_data = h.seen.lock().unwrap().iter().filter(|g| matches!(g, Got::File { len, .. } if *len > 0)).count();
        let refused = h.seen.lock().unwrap().iter().filter(|g| matches!(g, Got::File { outcome: FileOutcome::Failed, .. })).count();
        assert!(with_data > 0 && refused > 0, "answered with data {with_data}, refused {refused}");
        h.p.close();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A plug-in that asks for `requests` requests on "go", each answered with `body` bytes by the system; on the
    /// stepped runner.
    fn asking(requests: u32, body: usize) -> (Plugins, Rc<RefCell<Vec<Task>>>, Seen) {
        let (seen, files, pictures): (Seen, FileMap, Pictures) = Default::default();
        let script: Script = Box::new(move |got, _| {
            Ok(match got {
                Got::Open => vec![ui(node("t", Kind::Divider))],
                Got::Input(t) if t == "go" => (1..=requests).map(|r| http_action(r, Method::Get, 9, "/", &[])).collect(),
                _ => vec![],
            })
        });
        let system = System {
            downloads: Arc::new(|| None),
            reveal: Arc::new(|_: &Path| {}),
            http: Arc::new(move |_: &HttpJob, _: &dyn Fn() -> bool| Some((HttpOutcome::Response { status: 200, headers: vec![] }, vec![0; body]))),
        };
        let runtime = Box::new(Once(vec![plugin("p", &["p"])], RefCell::new(Some(script)), seen.clone(), files, pictures));
        let (mut p, tasks) = Plugins::stepped(runtime, system, None);
        assert!(p.open_row(0, "p").is_some());
        run_dry(&mut p, &tasks, &mut |_, _| {});
        (p, tasks, seen)
    }

    /// The HTTP answers the plug-in was handed: request, outcome, body length.
    fn http_answers(seen: &Seen) -> Vec<(u32, HttpOutcome, usize)> {
        seen.lock().unwrap().iter().filter_map(|g| if let Got::Http { request, outcome, len } = g { Some((request.0, outcome.clone(), *len)) } else { None }).collect()
    }

    /// #61 review P1, round 3 (Astra): an HTTP answer is counted from the moment the HTTP thread has it, before the
    /// window takes it: three answers of 10 bytes waiting in the channel to the window, not yet polled, are 30 bytes
    /// counted, each holding its request's place, until the session took them.
    #[test]
    fn http_answers_waiting_for_the_plugin_are_bounded() {
        let (mut p, tasks, seen) = asking(3, 10);
        p.input("go");
        assert_eq!(turn_at(&tasks, 0), Turn::Did);
        let o = p.open.as_ref().unwrap();
        assert_eq!(o.pieces(Hold::Send), 3, "counted on the plug-in's thread, before the window took the requests");
        p.poll();
        let http = tasks.borrow().len() - 1;
        for i in 1..=3 {
            assert_eq!(turn_at(&tasks, http), Turn::Did);
            let o = p.open.as_ref().unwrap();
            assert_eq!((o.pieces(Hold::Send), o.pieces(Hold::Receive), o.count(Hold::Receive)), (3 - i, i, 10 * i as u64), "the body's count became the answer's, nothing polled");
        }
        p.poll();
        let o = p.open.as_ref().unwrap();
        assert_eq!((o.pieces(Hold::Receive), o.count(Hold::Receive)), (3, 30), "handed to the plug-in's thread, not yet taken");
        o.books().unwrap();
        run_dry(&mut p, &tasks, &mut |p, _| p.open.as_ref().unwrap().books().unwrap());
        assert_eq!(http_answers(&seen), (1..=3).map(|r| (r, HttpOutcome::Response { status: 200, headers: vec![] }, 10)).collect::<Vec<_>>());
        p.open.as_ref().unwrap().settled().unwrap();
    }

    /// Round 3 (Astra): the peak before the window polls. With most of what may wait already waiting, the HTTP thread
    /// finishes request after request while the window takes nothing: the answers waiting never pass
    /// [`MAX_RECEIVING`] (nor the host [`MAX_HELD`]), each request keeps its place from body to answer, and the
    /// answers past it are told `too_large` on the HTTP thread, without their bodies.
    #[test]
    fn the_answers_waiting_before_the_window_polls_stay_within_the_limit() {
        let (mut p, tasks, seen) = asking(MAX_REQUESTS as u32, 10);
        let books = p.open.as_ref().unwrap().books.clone();
        // As if most of what may wait were already waiting (it holds a request's place too).
        let waiting = books.take(Hold::Receive, MAX_RECEIVING - 25).unwrap();
        p.input("go");
        assert_eq!(turn_at(&tasks, 0), Turn::Did);
        let c = books.counts();
        assert_eq!((c.n(Hold::Send), c.n(Hold::Receive)), (MAX_REQUESTS - 1, 1), "the last request past the requests' limit holds nothing");
        p.poll();
        let http = tasks.borrow().len() - 1;
        let mut peak = 0;
        for i in 1..MAX_REQUESTS {
            assert_eq!(turn_at(&tasks, http), Turn::Did);
            let c = books.counts();
            assert!(c.bytes(Hold::Receive) <= MAX_RECEIVING && c.total() <= MAX_HELD, "{c:?}");
            assert_eq!(c.n(Hold::Send) + c.n(Hold::Receive), MAX_REQUESTS, "each keeps its place: {c:?}");
            assert_eq!(c.bytes(Hold::Receive), MAX_RECEIVING - 25 + 10 * i.min(2) as u64, "two fit; the others are kept without their bodies");
            peak = peak.max(c.bytes(Hold::Receive));
        }
        assert_eq!(peak, MAX_RECEIVING - 5);
        assert_eq!(p.pending, MAX_REQUESTS - 1, "the window has taken none of them");
        drop(waiting);
        run_dry(&mut p, &tasks, &mut |p, _| p.open.as_ref().unwrap().books().unwrap());
        let got = http_answers(&seen);
        assert_eq!(got[0], (MAX_REQUESTS as u32, HttpOutcome::Unreachable, 0), "past the requests' limit, answered at once");
        assert_eq!(got[1..3], [(1, HttpOutcome::Response { status: 200, headers: vec![] }, 10), (2, HttpOutcome::Response { status: 200, headers: vec![] }, 10)]);
        assert!(got[3..].iter().all(|(_, o, len)| *o == HttpOutcome::TooLarge && *len == 0), "{got:?}");
        assert_eq!(got.len(), MAX_REQUESTS);
        p.open.as_ref().unwrap().settled().unwrap();
    }

    /// Round 4 (Astra): the host holds at most [`MAX_HELD`] for a plug-in across the kinds: exactly that much, of
    /// three kinds together, is held; one byte more, of any kind, is refused, and an answer one byte past it is told
    /// `too_large`; what is let go can be held again.
    #[test]
    fn the_host_holds_at_most_max_held_across_the_kinds() {
        let books = Arc::new(Books::default());
        let read = books.take(Hold::Read, MAX_READING).unwrap();
        let picture = books.take(Hold::Picture, MAX_PICTURE_BYTES).unwrap();
        let rest = MAX_HELD - MAX_READING - MAX_PICTURE_BYTES;
        assert!(rest < MAX_RECEIVING, "the whole binds before the answers' own limit");
        let (answer, fits) = books.take(Hold::Send, 0).unwrap().into_answer(rest);
        assert!(fits, "an answer that fills the whole exactly");
        assert_eq!(books.counts().total(), MAX_HELD);
        for kind in [Hold::Read, Hold::Send, Hold::Receive, Hold::Write, Hold::Picture] {
            assert!(books.take(kind, 1).is_none(), "one byte more of {kind:?}");
        }
        let (past, fits) = books.take(Hold::Send, 0).unwrap().into_answer(1);
        assert!(!fits && past.bytes == 0, "an answer one byte past the whole is told too_large, without its body");
        drop(past);
        assert_eq!(books.counts().total(), MAX_HELD);
        drop(picture);
        let write = books.take(Hold::Write, MAX_PICTURE_BYTES).expect("what was let go is held again");
        assert_eq!(books.counts().total(), MAX_HELD);
        assert!(books.take(Hold::Write, 1).is_none());
        drop((read, answer, write));
        assert_eq!(books.counts(), Counts::default());
    }

    /// Round 4 (Astra): an answer's count goes as soon as the session took it, before what it asks for in return is
    /// counted: a plug-in that reads one file after another, each asked for in answer to the last and each counted as
    /// most of the reads' limit, gets them all, with nothing else on its way.
    #[test]
    fn one_read_after_another_each_near_the_limit_is_answered() {
        let dir = temp_dir("one-after-another");
        let file = dir.join("f.bin");
        std::fs::write(&file, b"12345").unwrap();
        let (seen, files, pictures): (Seen, FileMap, Pictures) = Default::default();
        let near = MAX_READING / 2 + 1;
        for f in 1..=3 {
            files.lock().unwrap().insert(FileId(f), Dropped { path: file.clone(), name: "f.bin".into(), size: near });
        }
        let script: Script = Box::new(|got, ctx| {
            let read = |r: u32| Action::Read { request: RequestId(r), file: FileId(r), path: ctx.files[&FileId(r)].path.clone() };
            Ok(match got {
                Got::Open => vec![ui(node("t", Kind::Divider))],
                Got::Input(t) if t == "go" => vec![read(1)],
                Got::File { request, .. } if request.0 < 3 => vec![read(request.0 + 1)],
                _ => vec![],
            })
        });
        let runtime = Box::new(Once(vec![plugin("p", &["p"])], RefCell::new(Some(script)), seen.clone(), files, pictures));
        let (mut p, tasks) = Plugins::stepped(runtime, System::real(), None);
        assert!(p.open_row(0, "p").is_some());
        run_dry(&mut p, &tasks, &mut |_, _| {});
        p.input("go");
        run_dry(&mut p, &tasks, &mut |p, _| p.open.as_ref().unwrap().books().unwrap());
        let got: Vec<(u32, FileOutcome)> = seen.lock().unwrap().iter().filter_map(|g| if let Got::File { request, outcome, .. } = g { Some((request.0, outcome.clone())) } else { None }).collect();
        assert_eq!(got, (1..=3).map(|r| (r, FileOutcome::Data { size: 5 })).collect::<Vec<_>>());
        p.open.as_ref().unwrap().settled().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Round 4 (Astra): with every request's place taken, a plug-in that asks for one more as each answer comes has it
    /// sent: the answer it took gave its place back first.
    #[test]
    fn a_request_asked_for_in_answer_to_one_takes_its_place() {
        let (seen, files, pictures): (Seen, FileMap, Pictures) = Default::default();
        let more = MAX_REQUESTS as u32 + 3;
        let script: Script = Box::new(move |got, _| {
            Ok(match got {
                Got::Open => vec![ui(node("t", Kind::Divider))],
                Got::Input(t) if t == "go" => (1..=MAX_REQUESTS as u32).map(|r| http_action(r, Method::Get, 9, "/", &[])).collect(),
                // One more in answer to each of the first answers.
                Got::Http { request, .. } if request.0 <= more - MAX_REQUESTS as u32 => vec![http_action(request.0 + MAX_REQUESTS as u32, Method::Get, 9, "/", &[])],
                _ => vec![],
            })
        });
        let system = System {
            downloads: Arc::new(|| None),
            reveal: Arc::new(|_: &Path| {}),
            http: Arc::new(|_: &HttpJob, _: &dyn Fn() -> bool| Some((HttpOutcome::Response { status: 200, headers: vec![] }, vec![0; 10]))),
        };
        let runtime = Box::new(Once(vec![plugin("p", &["p"])], RefCell::new(Some(script)), seen.clone(), files, pictures));
        let (mut p, tasks) = Plugins::stepped(runtime, system, None);
        assert!(p.open_row(0, "p").is_some());
        run_dry(&mut p, &tasks, &mut |_, _| {});
        p.input("go");
        run_dry(&mut p, &tasks, &mut |p, _| p.open.as_ref().unwrap().books().unwrap());
        let mut got = http_answers(&seen);
        got.sort_by_key(|(r, _, _)| *r);
        assert_eq!(got, (1..=more).map(|r| (r, HttpOutcome::Response { status: 200, headers: vec![] }, 10)).collect::<Vec<_>>(), "none answered unreachable");
        p.open.as_ref().unwrap().settled().unwrap();
    }

    /// Round 4 (Astra): a dropped file the tree shows waits to be decoded while the whole is held; once the session
    /// took the read that held it, the decode starts and the picture is drawn (no placeholder left for good).
    #[test]
    fn a_decode_waiting_for_room_starts_once_a_read_is_taken() {
        let dir = temp_dir("waiting-decode");
        let (png_file, big) = (dir.join("a.png"), dir.join("big.bin"));
        let mut png = Vec::new();
        image_png(&mut png);
        std::fs::write(&png_file, &png).unwrap();
        std::fs::write(&big, b"12345").unwrap();
        let (seen, files, pictures): (Seen, FileMap, Pictures) = Default::default();
        files.lock().unwrap().insert(FileId(1), Dropped { path: png_file.clone(), name: "a.png".into(), size: png.len() as u64 });
        // Counted as the whole of the reads' limit, as it was dropped.
        files.lock().unwrap().insert(FileId(2), Dropped { path: big.clone(), name: "big.bin".into(), size: MAX_READING });
        let script: Script = Box::new(|got, ctx| {
            Ok(match got {
                Got::Open => vec![ui(node("t", Kind::Divider))],
                Got::Input(t) if t == "go" => vec![
                    Action::Read { request: RequestId(1), file: FileId(2), path: ctx.files[&FileId(2)].path.clone() },
                    ui(node("p", Kind::Picture { picture: pui::Picture::File { file: FileId(1) }, caption: String::new() })),
                ],
                _ => vec![],
            })
        });
        let runtime = Box::new(Once(vec![plugin("p", &["p"])], RefCell::new(Some(script)), seen.clone(), files, pictures));
        let (mut p, tasks) = Plugins::stepped(runtime, System::real(), None);
        assert!(p.open_row(0, "p").is_some());
        run_dry(&mut p, &tasks, &mut |_, _| {});
        // As if a write as large as the writes' limit were on its way: with the read, the whole is held.
        let write = p.open.as_ref().unwrap().books.take(Hold::Write, MAX_WRITING).unwrap();
        p.input("go");
        assert_eq!(turn_at(&tasks, 0), Turn::Did);
        p.poll();
        let o = p.open.as_ref().unwrap();
        assert_eq!(o.held(), MAX_HELD);
        assert!(o.decoding.is_empty() && !o.decoded.contains_key(&FileId(1)), "no room to decode: it waits");
        assert_eq!(p.pending, 1, "only the read on its way");
        run_dry(&mut p, &tasks, &mut |p, _| p.open.as_ref().unwrap().books().unwrap());
        assert!(seen.lock().unwrap().iter().any(|g| matches!(g, Got::File { outcome: FileOutcome::Data { size: 5 }, .. })));
        assert_eq!(p.panel_scene().unwrap().pictures.len(), 1, "decoded once the read was taken");
        drop(write);
        p.open.as_ref().unwrap().settled().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Round 3 (Astra): what the session asks for is counted on its plug-in's thread before it is handed on: writes'
    /// bytes and a picture's (with what decoding it takes) waiting for the window are counted before it polls, a
    /// write past the writes' limit holds no bytes on its way, and each count goes once its data does (written,
    /// decoded into the picture kept).
    #[test]
    fn writes_and_pictures_are_counted_before_the_window_takes_them() {
        let (seen, files, pictures): (Seen, FileMap, Pictures) = Default::default();
        let mut png = Vec::new();
        image_png(&mut png);
        let encoded = png.len() as u64;
        pictures.lock().unwrap().insert(PictureId(1), png);
        let script: Script = Box::new(|got, _| {
            let shown = ui(node("p", Kind::Picture { picture: pui::Picture::Sent { picture: PictureId(1) }, caption: String::new() }));
            Ok(match got {
                Got::Open => vec![ui(node("t", Kind::Divider))],
                Got::Input(t) if t == "go" => {
                    let mut out: Vec<Action> = (1..=MAX_WRITES as u32 + 1).map(|r| Action::Write { request: RequestId(r), name: format!("w{r}.txt"), bytes: vec![1; 10], beside: None }).collect();
                    out.push(Action::Picture(PictureId(1)));
                    out.push(shown);
                    out
                }
                _ => vec![],
            })
        });
        // No folder to write into: every write is answered `failed`, its bytes let go all the same.
        let system = System { downloads: Arc::new(|| None), reveal: Arc::new(|_: &Path| {}), http: Arc::new(|_: &HttpJob, _: &dyn Fn() -> bool| None) };
        let runtime = Box::new(Once(vec![plugin("p", &["p"])], RefCell::new(Some(script)), seen.clone(), files, pictures));
        let (mut p, tasks) = Plugins::stepped(runtime, system, None);
        assert!(p.open_row(0, "p").is_some());
        run_dry(&mut p, &tasks, &mut |_, _| {});
        p.input("go");
        assert_eq!(turn_at(&tasks, 0), Turn::Did);
        // Not polled: the batch waits in the channel to the window.
        let o = p.open.as_ref().unwrap();
        assert_eq!((o.pieces(Hold::Write), o.count(Hold::Write)), (MAX_WRITES, 10 * MAX_WRITES as u64));
        assert_eq!(o.count(Hold::Picture), encoded + 3 * 4, "the encoded bytes and what decoding 3 × 1 pixels takes");
        o.books().unwrap();
        run_dry(&mut p, &tasks, &mut |p, _| p.open.as_ref().unwrap().books().unwrap());
        let written = seen.lock().unwrap().iter().filter(|g| matches!(g, Got::Written { outcome: Err(WriteOutcome::Failed), .. })).count();
        assert_eq!(written, MAX_WRITES + 1, "every write answered");
        let o = p.open.as_ref().unwrap();
        o.settled().unwrap();
        assert_eq!((o.pieces(Hold::Write), o.count(Hold::Picture)), (0, 3 * 4), "the writes' bytes gone, the picture kept by its pixels");
    }

    /// Round 2, item 3: a picture sent again and again in one batch is decoded once, and a decode left behind by a
    /// newer one is counted until it comes back, then dropped for the newer: the pictures' count is always what is
    /// held, and comes back to the pictures kept.
    #[test]
    fn a_picture_sent_again_is_decoded_once_a_batch_and_counted_by_its_decodes() {
        let (seen, files, pictures): (Seen, FileMap, Pictures) = Default::default();
        let mut png = Vec::new();
        image_png(&mut png);
        pictures.lock().unwrap().insert(PictureId(1), png);
        let script: Script = Box::new(|got, _| {
            let shown = ui(node("p", Kind::Picture { picture: pui::Picture::Sent { picture: PictureId(1) }, caption: String::new() }));
            Ok(match got {
                Got::Open => vec![shown],
                Got::Input(_) => vec![Action::Picture(PictureId(1)), Action::Picture(PictureId(1)), Action::Picture(PictureId(1)), shown],
                _ => vec![],
            })
        });
        let runtime = Box::new(Once(vec![plugin("p", &["p"])], RefCell::new(Some(script)), seen, files, pictures));
        let (mut p, tasks) = Plugins::stepped(runtime, System::real(), None);
        assert!(p.open_row(0, "p").is_some());
        run_dry(&mut p, &tasks, &mut |_, _| {});
        p.input("a");
        assert_eq!(turn_at(&tasks, 0), Turn::Did);
        p.poll();
        assert_eq!(p.pending, 1, "one decode for the three copies");
        // A second batch while the first decode waits: two decodes on their way, each counted.
        p.input("b");
        assert_eq!(turn_at(&tasks, 0), Turn::Did);
        p.poll();
        let o = p.open.as_ref().unwrap();
        assert_eq!((o.pieces(Hold::Picture), p.pending), (2, 2));
        o.books().unwrap();
        run_dry(&mut p, &tasks, &mut |p, _| p.open.as_ref().unwrap().books().unwrap());
        let o = p.open.as_ref().unwrap();
        o.settled().unwrap();
        assert_eq!(o.sent.len(), 1);
        assert_eq!(o.count(Hold::Picture), 3 * 4, "the one picture kept, 3 × 1 pixels");
        assert_eq!(p.panel_scene().unwrap().pictures.len(), 1);
    }

    /// #61 review B1: a plug-in's picture is counted by what its header says decoding takes, before it is decoded:
    /// a small PNG that says thousands of pixels a side is not decoded at all.
    #[test]
    fn a_picture_that_says_too_many_pixels_is_not_decoded() {
        let (seen, files, pictures): (Seen, FileMap, Pictures) = Default::default();
        let mut bomb = Vec::new();
        png_saying(&mut bomb, 5_000, 5_000);
        assert_eq!(Picture::sent_size(&bomb), Some((5_000, 5_000)));
        pictures.lock().unwrap().insert(PictureId(1), bomb);
        let script: Script = Box::new(|got, _| {
            Ok(match got {
                Got::Open => vec![Action::Picture(PictureId(1)), ui(node("p", Kind::Picture { picture: pui::Picture::Sent { picture: PictureId(1) }, caption: String::new() }))],
                _ => vec![],
            })
        });
        let runtime = Box::new(Once(vec![plugin("p", &["p"])], RefCell::new(Some(script)), seen, files, pictures));
        let (mut p, tasks) = Plugins::stepped(runtime, System::real(), None);
        assert!(p.open_row(0, "p").is_some());
        assert_eq!(turn_at(&tasks, 0), Turn::Did);
        p.poll();
        assert_eq!(p.pending, 0, "no decode started");
        let o = p.open.as_ref().unwrap();
        assert_eq!((o.count(Hold::Picture), o.sent.len()), (0, 0));
        assert!(p.panel_scene().unwrap().pictures.is_empty());
    }

    /// A small seeded generator for the property test (xorshift64*).
    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            let mut x = self.0;
            x ^= x >> 12;
            x ^= x << 25;
            x ^= x >> 27;
            self.0 = x;
            x.wrapping_mul(0x2545_F491_4F6C_DD1D)
        }
        fn below(&mut self, n: u64) -> u64 {
            self.next() % n
        }
        fn chance(&mut self, percent: u64) -> bool {
            self.below(100) < percent
        }
    }

    /// What the property test sees from outside the program: the sessions that stopped (closed by the test, or by
    /// their own fault or close), and what the system was asked to do, by the session that asked. The writes are
    /// files in `out`, named after their session.
    struct World {
        stopped: Mutex<BTreeSet<u32>>,
        done: Mutex<Vec<(String, u32)>>,
        out: PathBuf,
        writes: Mutex<BTreeSet<String>>,
        /// The test's own ledger of HTTP answers, kept apart from the program's books: by session, the answers the
        /// system gave (pieces, bytes), and those the session was handed.
        answers: Mutex<BTreeMap<u32, (usize, u64)>>,
        taken: Mutex<BTreeMap<u32, (usize, u64)>>,
    }

    impl World {
        /// The session stops: the writes made so far are taken as made before, so any file of it found later was
        /// written after its stop.
        fn stop(&self, session: u32) {
            self.new_writes();
            self.stopped.lock().unwrap().insert(session);
        }

        /// The files written since the last look, each checked as carried out for its session.
        fn new_writes(&self) {
            let names: Vec<String> = std::fs::read_dir(&self.out).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
            for name in names {
                if self.writes.lock().unwrap().insert(name.clone()) {
                    self.carry_out("a write", session_in(&name));
                }
            }
        }

        /// The system does `what` for `session`: never once it stopped.
        fn carry_out(&self, what: &str, session: u32) {
            assert!(!self.stopped.lock().unwrap().contains(&session), "{what} carried out for session {session} after it stopped");
            self.done.lock().unwrap().push((what.to_string(), session));
        }

        /// Into the ledger: `bytes` more in `ledger` for `session`.
        fn record(ledger: &Mutex<BTreeMap<u32, (usize, u64)>>, session: u32, bytes: u64) {
            let mut l = ledger.lock().unwrap();
            let e = l.entry(session).or_default();
            e.0 += 1;
            e.1 += bytes;
        }

        /// The answers the system gave `session` and the session was not yet handed, by the ledger.
        fn waiting(&self, session: u32) -> (usize, u64) {
            let given = self.answers.lock().unwrap().get(&session).copied().unwrap_or_default();
            let taken = self.taken.lock().unwrap().get(&session).copied().unwrap_or_default();
            assert!(taken.0 <= given.0 && taken.1 <= given.1, "session {session} was handed answers the system never gave: {taken:?} of {given:?}");
            (given.0 - taken.0, given.1 - taken.1)
        }
    }

    /// The session's number in a name the property test gave: `s<n>` up to the first character that is no digit.
    fn session_in(text: &str) -> u32 {
        let at = text.find('s').expect("a session's name") + 1;
        text[at..].chars().take_while(char::is_ascii_digit).collect::<String>().parse().expect("a session number")
    }

    /// What the property test's plug-in was handed.
    enum Handed {
        Open,
        Input,
        Event(pui::Event),
        Drop,
        Answer,
        Close,
    }

    /// The property test's plug-in: each open is a session of its own, numbered, that draws trees at random and asks
    /// for reads, writes, requests, pictures (the same one twice in a batch at times) and 打开所在文件夹, each named
    /// after it; it stops itself now and then (out of time, stopped, closed). It checks every event and drop it is
    /// handed against the latest tree it gave.
    struct Fuzzed {
        session: u32,
        rng: Rng,
        world: Arc<World>,
        latest: Option<Tree>,
        go: bool,
        zone: bool,
        multiple: bool,
        rows: Vec<String>,
        pictures: Vec<PictureId>,
        files: BTreeMap<FileId, Dropped>,
        next: u32,
        png: Vec<u8>,
    }

    impl Fuzzed {
        fn tree(&self) -> Tree {
            let icon = self.files.keys().next().map(|f| pui::Picture::File { file: *f });
            let rows = self.rows.iter().map(|r| pui::ListRow { id: r.clone(), icon, title: r.clone(), subtitle: String::new(), right: String::new(), buttons: vec![] }).collect();
            let mut children = vec![node("go", Kind::Button { label: "go".into(), enabled: self.go }), node("re", Kind::Button { label: "re".into(), enabled: true }), node("l", Kind::List { rows })];
            if self.zone {
                children.push(node("drop", Kind::DropZone { label: "d".into(), accept: vec!["png".into(), "txt".into()], multiple: self.multiple }));
            }
            for p in &self.pictures {
                children.push(node(&format!("p{}", p.0), Kind::Picture { picture: pui::Picture::Sent { picture: *p }, caption: String::new() }));
            }
            Tree { root: node("root", Kind::Column { children }) }
        }

        fn request(&mut self) -> RequestId {
            self.next += 1;
            RequestId(self.next)
        }

        fn reads(&mut self) -> Vec<Action> {
            let files: Vec<(FileId, PathBuf)> = self.files.iter().map(|(f, d)| (*f, d.path.clone())).collect();
            if files.is_empty() {
                return Vec::new();
            }
            (0..1 + self.rng.below(3))
                .map(|_| {
                    let (file, path) = files[self.rng.below(files.len() as u64) as usize].clone();
                    Action::Read { request: self.request(), file, path }
                })
                .collect()
        }

        fn http(&mut self) -> Action {
            let request = self.request();
            let url = format!("https://example.com/s{}/{}", self.session, request.0);
            Action::Http { request, method: Method::Post, target: ft_plugin_core::url::parse(&url).unwrap(), url, headers: vec![], body: vec![2; 8] }
        }

        fn respond(&mut self, handed: Handed) -> Result<Vec<Action>, Fault> {
            if let Handed::Event(e) = &handed {
                let latest = self.latest.as_ref().expect("an event before any tree");
                assert!(event_fits(latest, e), "session {} was handed an event of a tree it replaced: {e:?}", self.session);
            }
            if !matches!(handed, Handed::Close) && self.rng.chance(3) {
                self.world.stop(self.session);
                return Err(Fault::Trap(if self.rng.chance(50) { Trap::Time } else { Trap::Cancelled }));
            }
            let s = self.session;
            let mut out = Vec::new();
            match handed {
                Handed::Event(pui::Event::Clicked { id }) if id == "go" => {
                    self.go = false;
                    let request = self.request();
                    out.push(Action::Write { request, name: format!("s{s}-{}.txt", request.0), bytes: vec![1; 16], beside: None });
                    out.push(self.http());
                    out.push(Action::Reveal { path: PathBuf::from(format!("s{s}")) });
                    out.extend(self.reads());
                    let picture = PictureId(1 + self.rng.below(3) as u32);
                    if !self.pictures.contains(&picture) {
                        self.pictures.push(picture);
                    }
                    out.push(Action::Picture(picture));
                    if self.rng.chance(50) {
                        out.push(Action::Picture(picture));
                    }
                }
                Handed::Event(pui::Event::Clicked { .. }) => {
                    self.go = true;
                    self.zone = self.rng.chance(70);
                    self.multiple = self.rng.chance(50);
                }
                Handed::Event(pui::Event::RowClicked { row, .. }) => self.rows.retain(|r| *r != row),
                Handed::Event(pui::Event::Dropped { .. }) | Handed::Drop => out.extend(self.reads()),
                Handed::Input | Handed::Open => {
                    self.zone = self.rng.chance(70);
                    if self.rows.len() < 5 && self.rng.chance(60) {
                        let row = format!("r{}", self.next);
                        self.next += 1;
                        self.rows.push(row);
                    }
                    if self.pictures.len() > 1 && self.rng.chance(20) {
                        self.pictures.remove(0);
                    }
                }
                Handed::Answer => {
                    if self.rng.chance(30) {
                        out.extend(self.reads());
                    }
                    if self.rng.chance(20) {
                        out.push(self.http());
                    }
                }
                Handed::Event(_) | Handed::Close => {}
            }
            if self.rng.chance(2) {
                self.world.stop(s);
                out.push(Action::Close);
                return Ok(out);
            }
            if matches!(out.last(), Some(Action::Picture(_)) | None) || self.rng.chance(80) {
                let tree = self.tree();
                self.latest = Some(tree.clone());
                out.push(Action::Ui(tree));
            }
            Ok(out)
        }
    }

    impl Running for Fuzzed {
        fn input(&mut self, _: &str) -> Result<Vec<Action>, Fault> {
            self.respond(Handed::Input)
        }
        fn event(&mut self, event: pui::Event) -> Result<Vec<Action>, Fault> {
            self.respond(Handed::Event(event))
        }
        fn drop_files(&mut self, zone: &str, files: Vec<Dropped>) -> Result<Vec<Action>, Fault> {
            let mut told = Vec::new();
            for d in files {
                self.next += 1;
                let file = FileId(self.next);
                told.push(pui::DroppedFile { file, name: d.name.clone(), size: d.size });
                self.files.insert(file, d);
            }
            let event = pui::Event::Dropped { id: zone.into(), files: told };
            let latest = self.latest.as_ref().expect("a drop before any tree");
            assert!(event_fits(latest, &event), "session {} was handed a drop on a zone its tree no longer has", self.session);
            self.respond(Handed::Drop)
        }
        fn file_read(&mut self, _: RequestId, _: FileOutcome, _: Vec<u8>) -> Result<Vec<Action>, Fault> {
            self.respond(Handed::Answer)
        }
        fn written(&mut self, _: RequestId, _: Result<PathBuf, WriteOutcome>) -> Result<Vec<Action>, Fault> {
            self.respond(Handed::Answer)
        }
        fn http(&mut self, _: RequestId, outcome: HttpOutcome, body: Vec<u8>) -> Result<Vec<Action>, Fault> {
            // An answer the system gave (one refused at once, past the requests' limit, is `unreachable`).
            if matches!(outcome, HttpOutcome::Response { .. }) {
                World::record(&self.world.taken, self.session, body.len() as u64);
            }
            self.respond(Handed::Answer)
        }
        fn close(&mut self) -> Result<Vec<Action>, Fault> {
            self.respond(Handed::Close)
        }
        fn picture(&self, _: PictureId) -> Option<Vec<u8>> {
            Some(self.png.clone())
        }
        fn file(&self, id: FileId) -> Option<Dropped> {
            self.files.get(&id).cloned()
        }
    }

    /// The property test's plug-ins: the fuzzed one, when installed. Each opener is a new session, numbered when it
    /// is made.
    struct FuzzRuntime {
        plugins: Vec<Plugin>,
        world: Arc<World>,
        sessions: Arc<AtomicU32>,
        seed: u64,
    }

    impl Runtime for FuzzRuntime {
        fn plugins(&self) -> &[Plugin] {
            &self.plugins
        }
        fn icon(&self, _: &str) -> Option<Vec<u8>> {
            None
        }
        fn opener(&self, _: &str) -> Option<Opener> {
            let session = self.sessions.fetch_add(1, Ordering::SeqCst) + 1;
            let (world, seed) = (self.world.clone(), self.seed);
            Some(Box::new(move |_: Stop| {
                let mut png = Vec::new();
                image_png(&mut png);
                let mut f = Fuzzed {
                    session,
                    rng: Rng(seed ^ (u64::from(session) << 32) | 1),
                    world,
                    latest: None,
                    go: true,
                    zone: true,
                    multiple: false,
                    rows: Vec::new(),
                    pictures: Vec::new(),
                    files: BTreeMap::new(),
                    next: 0,
                    png,
                };
                let first = f.respond(Handed::Open)?;
                Ok((Box::new(f) as Box<dyn Running>, first))
            }))
        }
    }

    /// The books of the open panel, at any moment: none past its limit, the host holding no more than [`MAX_HELD`]
    /// for the plug-in, the pictures counted at least as those kept; and while `session`'s generation is the live
    /// one, the answers counted are, piece by piece and byte by byte, those the test's own ledger has given and not
    /// yet handed to it: whichever thread or channel they wait in, none uncounted.
    fn books_hold(p: &Plugins, world: &World, session: Option<u32>) {
        let Some(o) = p.open.as_ref() else { return };
        o.books().unwrap();
        let (Some(s), true) = (session, o.calls.is_some() && p.live.load(Ordering::Acquire) == o.gen) else { return };
        let (n, bytes) = world.waiting(s);
        assert_eq!((o.pieces(Hold::Receive), o.count(Hold::Receive)), (n, bytes), "session {s}: the answers counted are not those waiting");
    }

    /// Round 2: the property test. Events, drops, inputs, trees, answers, stops (the plug-in's own, a close, a
    /// removal by a rescan) and the turns of every loop come in an order a seeded generator picks, trial after trial.
    /// At no point may
    /// - an HTTP request, a write or a 打开所在文件夹 be carried out for a session that stopped,
    /// - an event or a drop made on a tree the session replaced be handed to it,
    /// - a count go below nothing (the books' own check), stop matching what it counts, or pass its limit, or the
    ///   host hold more than [`MAX_HELD`] for the plug-in;
    ///
    /// and once nothing is on its way, nothing may still be counted (no leak).
    #[test]
    fn no_interleaving_breaks_the_generations_or_the_books() {
        let base = temp_dir("fuzz");
        let png_file = base.join("a.png");
        let mut png = Vec::new();
        image_png(&mut png);
        std::fs::write(&png_file, &png).unwrap();
        let txt = base.join("b.txt");
        std::fs::write(&txt, b"text").unwrap();
        let folder = base.join("c.png");
        std::fs::create_dir_all(&folder).unwrap();
        let gone = base.join("gone.png");
        let candidates = [png_file.clone(), txt.clone(), folder.clone(), gone.clone()];
        for trial in 0..300u64 {
            eprintln!("trial {trial}");
            let out = base.join(format!("out{trial}"));
            std::fs::create_dir_all(&out).unwrap();
            let world = Arc::new(World { stopped: Mutex::default(), done: Mutex::default(), out: out.clone(), writes: Mutex::default(), answers: Mutex::default(), taken: Mutex::default() });
            let sessions = Arc::new(AtomicU32::new(0));
            let installed = Arc::new(AtomicBool::new(true));
            let seed = 0x9E37_79B9_7F4A_7C15 ^ (trial + 1).wrapping_mul(0x1000_0000_01B3);
            let runtime_of = {
                let (world, sessions, installed) = (world.clone(), sessions.clone(), installed.clone());
                move || -> Box<dyn Runtime> {
                    let plugins = if installed.load(Ordering::SeqCst) { vec![plugin("p", &["p"])] } else { vec![] };
                    Box::new(FuzzRuntime { plugins, world: world.clone(), sessions: sessions.clone(), seed })
                }
            };
            let scan: Scan = Arc::new(runtime_of.clone());
            let (w1, w2, into) = (world.clone(), world.clone(), out.clone());
            let system = System {
                downloads: Arc::new(move || Some(into.clone())),
                reveal: Arc::new(move |path: &Path| w1.carry_out("a 打开所在文件夹", session_in(&path.to_string_lossy()))),
                http: Arc::new(move |job: &HttpJob, _: &dyn Fn() -> bool| {
                    let session = session_in(&job.target.path);
                    w2.carry_out("an HTTP request", session);
                    World::record(&w2.answers, session, 32);
                    Some((HttpOutcome::Response { status: 200, headers: vec![] }, vec![3; 32]))
                }),
            };
            let (mut p, tasks) = Plugins::stepped(runtime_of(), system, Some(scan));
            let mut rng = Rng(seed);
            let mut current: Option<u32> = None;
            let after = {
                let world = world.clone();
                move |p: &mut Plugins, o: Outcome, current: &mut Option<u32>| {
                    if o.closed || !p.is_open() {
                        if let Some(s) = current.take() {
                            world.stop(s);
                        }
                    }
                    books_hold(p, &world, *current);
                }
            };
            for _ in 0..80 {
                match rng.below(13) {
                    0 if !p.is_open() => {
                        if p.open_row(0, "p").is_some() {
                            current = Some(sessions.load(Ordering::SeqCst));
                        }
                    }
                    0 | 1 => {
                        let id = if rng.chance(70) { "go" } else { "re" };
                        p.panel_event(PanelEvent::Component(pui::Event::Clicked { id: id.into() }));
                    }
                    2 => {
                        let row = p.open.as_ref().and_then(|o| o.tree.clone()).and_then(|t| match t.find("l").map(|n| n.kind.clone()) {
                            Some(Kind::List { rows }) if !rows.is_empty() => Some(rows[rng.below(rows.len() as u64) as usize].id.clone()),
                            _ => None,
                        });
                        if let Some(row) = row {
                            p.panel_event(PanelEvent::Component(pui::Event::RowClicked { list: "l".into(), row }));
                        }
                    }
                    3 => {
                        let paths = (0..1 + rng.below(4)).map(|_| candidates[rng.below(candidates.len() as u64) as usize].clone()).collect();
                        p.panel_event(PanelEvent::Dropped { id: "drop".into(), paths });
                    }
                    4 => {
                        p.input(&format!("t{}", rng.below(100)));
                    }
                    5..=7 => {
                        for _ in 0..1 + rng.below(3) {
                            let n = tasks.borrow().len();
                            if n > 0 {
                                turn_at(&tasks, rng.below(n as u64) as usize);
                            }
                            world.new_writes();
                        }
                    }
                    8 | 9 => {
                        if let Ok(back) = p.results.try_recv() {
                            let o = p.take(back);
                            after(&mut p, o, &mut current);
                        }
                    }
                    10 => {
                        if p.is_open() && rng.chance(40) {
                            if let Some(s) = current.take() {
                                world.stop(s);
                            }
                            p.close();
                        }
                    }
                    11 => {
                        installed.store(rng.chance(80), Ordering::SeqCst);
                        p.rescan();
                    }
                    _ => {
                        run_dry(&mut p, &tasks, &mut |p, o| after(p, o, &mut current));
                        world.new_writes();
                    }
                }
                books_hold(&p, &world, current);
            }
            run_dry(&mut p, &tasks, &mut |p, o| after(p, o, &mut current));
            world.new_writes();
            assert_eq!(p.pending, 0, "every job came back");
            if let Some(o) = p.open.as_ref() {
                o.settled().unwrap_or_else(|e| panic!("trial {trial}: {e}"));
                assert_eq!(o.busy, 0);
            }
            if let Some(s) = current.take() {
                world.stop(s);
            }
            p.close();
            run_dry(&mut p, &tasks, &mut |_, _| {});
            world.new_writes();
            drop(p);
            let _ = std::fs::remove_dir_all(&out);
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Modules written byte by byte for the host tests.
    mod wasm {
        fn leb(mut n: u32, out: &mut Vec<u8>) {
            loop {
                let b = (n & 0x7f) as u8;
                n >>= 7;
                if n == 0 {
                    out.push(b);
                    return;
                }
                out.push(b | 0x80);
            }
        }

        fn vec_of(bytes: &[u8]) -> Vec<u8> {
            let mut v = Vec::new();
            leb(bytes.len() as u32, &mut v);
            v.extend_from_slice(bytes);
            v
        }

        fn section(id: u8, count: u32, body: &[u8], out: &mut Vec<u8>) {
            let mut payload = Vec::new();
            leb(count, &mut payload);
            payload.extend_from_slice(body);
            out.push(id);
            out.extend(vec_of(&payload));
        }

        fn code(body: &[u8]) -> Vec<u8> {
            let mut b = vec![0x00];
            b.extend_from_slice(body);
            b.push(0x0b);
            vec_of(&b)
        }

        fn export(name: &str, kind: u8, index: u32, out: &mut Vec<u8>) {
            out.extend(vec_of(name.as_bytes()));
            out.push(kind);
            leb(index, out);
        }

        /// The ABI's four exports: `memory`, `ft_api` answering the API, `ft_alloc` answering 1024, and `ft_handle`
        /// spinning for ever (`loop br 0 end`).
        pub fn spinning() -> Vec<u8> {
            let mut out = vec![0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00];
            // Types: () -> i32, (i32) -> i32, (i32, i32) -> ().
            let types = [vec![0x60, 0x00, 0x01, 0x7f], vec![0x60, 0x01, 0x7f, 0x01, 0x7f], vec![0x60, 0x02, 0x7f, 0x7f, 0x00]];
            section(1, 3, &types.concat(), &mut out);
            section(3, 3, &[0, 1, 2], &mut out);
            section(5, 1, &[0x00, 0x01], &mut out);
            let mut exports = Vec::new();
            export("memory", 0x02, 0, &mut exports);
            export("ft_api", 0x00, 0, &mut exports);
            export("ft_alloc", 0x00, 1, &mut exports);
            export("ft_handle", 0x00, 2, &mut exports);
            section(7, 4, &exports, &mut out);
            let mut api = vec![0x41];
            leb(ft_plugin_core::API, &mut api);
            let codes = [code(&api), code(&[0x41, 0x80, 0x08]), code(&[0x03, 0x40, 0x0c, 0x00, 0x0b])];
            section(10, 3, &codes.concat(), &mut out);
            out
        }
    }

    /// A small PNG, written by hand: the signature, a header, one row of three red pixels, the end.
    pub(super) fn image_png(out: &mut Vec<u8>) {
        png_saying(out, 3, 1);
    }

    /// The same few bytes with a header that says `width` × `height` pixels (only a 3 × 1 picture's data follows).
    fn png_saying(out: &mut Vec<u8>, width: u32, height: u32) {
        fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
            out.extend_from_slice(&(data.len() as u32).to_be_bytes());
            let start = out.len();
            out.extend_from_slice(kind);
            out.extend_from_slice(data);
            let crc = crc32(&out[start..]);
            out.extend_from_slice(&crc.to_be_bytes());
        }
        fn crc32(bytes: &[u8]) -> u32 {
            let mut c = 0xFFFF_FFFFu32;
            for b in bytes {
                c ^= u32::from(*b);
                for _ in 0..8 {
                    c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
                }
            }
            !c
        }
        fn adler(bytes: &[u8]) -> u32 {
            let (mut a, mut b) = (1u32, 0u32);
            for x in bytes {
                a = (a + u32::from(*x)) % 65521;
                b = (b + a) % 65521;
            }
            (b << 16) | a
        }
        out.extend_from_slice(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);
        let mut header = Vec::new();
        header.extend_from_slice(&width.to_be_bytes());
        header.extend_from_slice(&height.to_be_bytes());
        header.extend_from_slice(&[8, 2, 0, 0, 0]);
        chunk(out, b"IHDR", &header);
        // One stored deflate block: the filter byte and three RGB pixels.
        let raw = [0u8, 255, 0, 0, 255, 0, 0, 255, 0, 0];
        let mut z = vec![0x78, 0x01, 0x01];
        z.extend_from_slice(&(raw.len() as u16).to_le_bytes());
        z.extend_from_slice(&(!(raw.len() as u16)).to_le_bytes());
        z.extend_from_slice(&raw);
        z.extend_from_slice(&adler(&raw).to_be_bytes());
        chunk(out, b"IDAT", &z);
        chunk(out, b"IEND", &[]);
    }
}

/// A fetch came back; posted by its thread to the launcher window. `WM_APP + 0x3E`: the value after the update's.
pub(super) const WM_PLUGINS: u32 = WM_APP + 0x3E;

/// Test builds only: a file in the data folder that points the store at a server of the test's own, one line per
/// setting: `url\t<releases address>` (a loopback address; anything else is refused) and `key\t<64 bytes of hex>`.
/// Read once at start; a normal build never reads it. Without the file, or without a `url` line, a test build's
/// store reaches no network at all.
#[cfg(feature = "desktop-tests")]
pub const TEST_FILE: &str = "store-test.txt";

/// Why a fetch of the index came to nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum FetchFailure {
    /// No connection, no name, a timeout, a cut.
    Unreachable(String),
    /// GitHub answered, but not with the file.
    Http(u32),
    /// The index or its signature was read but not believed (a redirect off GitHub among it).
    Unverifiable(String),
    /// The fetch was stopped (the pages were left, or the program is closing); nothing to say.
    Cancelled,
}

impl FetchFailure {
    fn line(&self) -> String {
        match self {
            FetchFailure::Unreachable(_) => text::UNREACHABLE.to_string(),
            FetchFailure::Http(s) => text::http(*s),
            FetchFailure::Unverifiable(_) => text::UNVERIFIABLE.to_string(),
            FetchFailure::Cancelled => String::new(),
        }
    }
}

/// A `GET` as the steps take it: the address and the body limit; the real one is [`guarded_get`]. A step makes its
/// requests one after another through it, so a getter that answers [`FetchError::Cancelled`] once stopped means no
/// request is sent after the stop.
pub(crate) type Getter<'a> = &'a dyn Fn(&str, usize) -> Result<Response, FetchError>;

/// The index and its signature fetched, the signature checked over the index's bytes, the shape checked.
pub(crate) fn fetch_index(get: Getter<'_>, releases: &str, key: &[u8; 64]) -> Result<Index, FetchFailure> {
    let body = |url: &str, limit: usize| -> Result<Vec<u8>, FetchFailure> {
        match get(url, limit) {
            Ok(Response { status: 200, body }) => Ok(body),
            Ok(Response { status, .. }) => Err(FetchFailure::Http(status)),
            Err(FetchError::TooLarge) => Err(FetchFailure::Unverifiable("over the size limit".into())),
            Err(FetchError::Cancelled) => Err(FetchFailure::Cancelled),
            Err(FetchError::Redirect(to)) => Err(FetchFailure::Unverifiable(format!("a redirect not followed: {to}"))),
            Err(e) => Err(FetchFailure::Unreachable(format!("{e:?}"))),
        }
    };
    let index_bytes = body(&index::index_url(releases), index::MAX_INDEX)?;
    let sig_bytes = body(&index::signature_url(releases), index::MAX_SIGNATURE)?;
    let signature = index::decode_signature(&String::from_utf8_lossy(&sig_bytes)).ok_or_else(|| FetchFailure::Unverifiable("the signature file is not 64 bytes of base64".into()))?;
    let hash = ft_update_win::crypto::sha256(&index_bytes).ok_or_else(|| FetchFailure::Unverifiable("the hash provider refused".into()))?;
    if !ft_update_win::crypto::verify_p256(key, &hash, &signature) {
        return Err(FetchFailure::Unverifiable("the signature did not verify".into()));
    }
    let text = std::str::from_utf8(&index_bytes).map_err(|_| FetchFailure::Unverifiable("the index is not UTF-8".into()))?;
    index::decode(text, releases).map_err(|r| FetchFailure::Unverifiable(r.to_string()))
}

/// The package of `entry` fetched to memory, its size and SHA-256 the index's, its archive and manifest checked
/// against the entry. `Err` is the line for the page.
pub(crate) fn fetch_package(get: Getter<'_>, entry: &Entry) -> Result<Package, String> {
    let bytes = match get(&entry.url, entry.size as usize) {
        Ok(Response { status: 200, body }) => body,
        Ok(Response { status, .. }) => return Err(format!("{} GitHub 返回了 {status}。", text::DOWNLOAD_FAILED)),
        Err(FetchError::TooLarge) => return Err(text::HASH_FAILED.to_string()),
        Err(FetchError::Cancelled) => return Err(text::DOWNLOAD_FAILED.to_string()),
        Err(_) => return Err(text::DOWNLOAD_FAILED.to_string()),
    };
    if bytes.len() as u64 != entry.size || ft_update_win::crypto::sha256(&bytes).is_none_or(|h| h != entry.sha256) {
        return Err(text::HASH_FAILED.to_string());
    }
    package::read_for(&bytes, entry).map_err(|r| text::package_refused(&r.to_string()))
}

/// Whether a redirect to `url` may be followed: one of GitHub's hosts over `https`, or the store's own origin (a test
/// build's loopback server; for a normal build that is `https://github.com`, already among GitHub's hosts): the
/// scheme, host and port as [`url::parse`] reads them, the parser the request goes out with.
fn may_follow(target: &str, releases: &str) -> bool {
    if index::may_redirect_to(target) {
        return true;
    }
    match (url::parse(target), url::parse(releases)) {
        (Some(u), Some(r)) => (u.secure, u.host, u.port) == (r.secure, r.host, r.port),
        _ => false,
    }
}

/// One `GET` of the store through the update module's WinHTTP, redirects checked hop by hop, stopped by `stop`.
fn guarded_get(url: &str, agent: &str, limit: usize, releases: &str, stop: &AtomicBool) -> Result<Response, FetchError> {
    let allow = |u: &str| may_follow(u, releases);
    http::get_guarded(url, agent, limit, &http::Redirects { allow: &allow, max: index::MAX_REDIRECTS }, stop)
}

/// What a thread brought back.
enum Arrived {
    Index(Result<Index, FetchFailure>),
    /// The package of the plug-in with this id, verified, or the line that says why not.
    Package(String, Result<Box<Package>, String>),
}

/// The step under way.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Job {
    Index,
    /// Fetching, then installing, the plug-in with this id and name.
    Install { id: String, name: String },
}

struct Live {
    /// The releases address; `None` for a build that reaches nothing.
    releases: Option<String>,
    user_agent: String,
    key: Option<[u8; 64]>,
    plugins_dir: PathBuf,
    record_file: PathBuf,
    record: Record,
    /// `plugins.json` was read at the start (or was not there). When it could not be read, nothing is known of the
    /// settings: `record` is the defaults with the store switch off, and nothing writes over the file this run.
    record_known: bool,
    /// `plugins.json` could not be written: the line says so until a write succeeds.
    record_unsaved: bool,
    /// Every folder under `plugins/` named like an id, as last scanned.
    found: Vec<Found>,
    /// The plug-ins turned off: `plugins/disabled.txt` ([`install::DISABLED`], the file the plug-in panel reads), as
    /// last read; a read that fails keeps what was read before, and `None` until one succeeds (each plug-in is shown
    /// 状态未知, never on).
    disabled: Option<Vec<String>>,
    index: Option<(Index, u64)>,
    /// The last fetch failed; with an index in hand, the page shows that index under a 刷新失败 line.
    index_failed: Option<FetchFailure>,
    job: Option<Job>,
    line: String,
    hwnd: isize,
    mailbox: Arc<Mutex<Vec<Arrived>>>,
    worker: Option<JoinHandle<()>>,
    /// The step under way's own stop: set when the pages are left (an index fetch), when 允许连接插件商店 is turned
    /// off (any step) or at exit; its thread sends no request after it is set, and its result is dropped.
    job_stop: Arc<AtomicBool>,
    /// Set at exit: a thread's result is dropped.
    cancel: Arc<AtomicBool>,
}

thread_local! {
    static LIVE: RefCell<Option<Live>> = const { RefCell::new(None) };
}

fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// `plugins/disabled.txt` as it is on disk; `None`, logged, when it cannot be read (never taken for an empty list).
fn read_disabled(fs: &dyn Fs, plugins_dir: &Path) -> Option<Vec<String>> {
    install::read_disabled(fs, plugins_dir)
        .map_err(|e| log(&format!("plugins: {} not read ({e}); the pages keep what they last read, or show 状态未知", install::DISABLED)))
        .ok()
}

fn nonce() -> String {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0).to_string()
}

/// `plugins.json` as stored, read through the same disk as the steps ([`install::read_record`]), and whether it is
/// known: none is the defaults. One that cannot be read, or that is there and cannot be understood (not JSON, not a
/// record, a format this build does not know), leaves nothing known of the settings: the defaults in memory with the
/// store switch off (nothing connects), and `false`, so that nothing writes over the file this run (the start makes
/// no settings, and no save happens).
fn read_record(file: &Path) -> (Record, bool) {
    let why = match install::read_record(&StdFs, file) {
        Ok(Ok(r)) => return (r, true),
        Ok(Err(e)) => format!("is not a record this build understands ({e:?})"),
        Err(e) => format!("could not be read ({e})"),
    };
    log(&format!("plugins: {} {why}; kept as it is: the store does not connect and no setting is written this run", record::FILE));
    (Record { store_allowed: false, ..Record::default() }, false)
}

/// What the store runs with: the one setting of a normal build, or a test build's overrides.
struct Setting {
    releases: Option<String>,
    key: Option<[u8; 64]>,
}

/// A normal build: the one address, unless 03's gate places this copy as a development build, which reaches nothing.
#[cfg(not(feature = "desktop-tests"))]
fn setting(_data_dir: &Path, place: Place) -> Setting {
    Setting { releases: (place != Place::Development).then(|| ft_plugin_store::RELEASES.to_string()), key: PUBLIC_KEY }
}

/// A test build: no network unless the test file names a loopback server.
#[cfg(feature = "desktop-tests")]
fn setting(data_dir: &Path, _place: Place) -> Setting {
    let mut s = Setting { releases: None, key: PUBLIC_KEY };
    let Ok(text) = std::fs::read_to_string(data_dir.join(TEST_FILE)) else {
        log(&format!("plugins: no {TEST_FILE}: a test build's store reaches no network"));
        return s;
    };
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        match line.split_once('\t').unwrap_or((line, "")) {
            ("url", url) if is_loopback(url) => s.releases = Some(url.to_string()),
            ("url", _) => log(&format!("plugins: {TEST_FILE}: the url is not a loopback address; refused, no network")),
            ("key", hex) => match ft_update_core::hex::decode(hex).and_then(|v| <[u8; 64]>::try_from(v).ok()) {
                Some(k) => s.key = Some(k),
                None => log(&format!("plugins: {TEST_FILE}: the key is not 64 bytes of hex; the build's own stays")),
            },
            _ => log(&format!("plugins: {TEST_FILE}: a line not understood")),
        }
    }
    log(&format!("plugins: {TEST_FILE} read; network {}", if s.releases.is_some() { "to the test's server" } else { "none" }));
    s
}

/// `http://127.x.x.x[:port]/...` or `http://localhost[:port]/...`, the only addresses a test build may reach, as
/// [`url::parse`] reads them.
#[cfg(feature = "desktop-tests")]
fn is_loopback(address: &str) -> bool {
    url::parse(address).is_some_and(|u| !u.secure && (u.host.eq_ignore_ascii_case("localhost") || u.host.starts_with("127.")))
}

/// Reads `plugins.json`, finishes or undoes the steps an earlier run left ([`install::start`]: the staging folder
/// cleaned, a plug-in set aside put back, the settings of a plug-in that is gone forgotten), scans the installed
/// plug-ins and places this copy. Called once, before the message loop, after the pages' hooks are installed. Nothing
/// is fetched here.
pub(super) fn start(version: &str, dev_build: bool, data_dir: &Path, data_dir_given: bool, hwnd: HWND) {
    let local_app_data = crate::storage::default_data_dir().parent().and_then(Path::parent).map(Path::to_path_buf).unwrap_or_default();
    let exe = std::env::current_exe().ok();
    let place = policy::place(exe.as_deref(), &local_app_data, dev_build, data_dir_given);
    let Setting { releases, key } = setting(data_dir, place);
    let plugins_dir = install::folder(data_dir);
    let record_file = data_dir.join(record::FILE);
    let (mut record, record_known) = read_record(&record_file);
    let install::Started { cleaned, found, forgotten, recorded, enabled_again, unknown } = install::start(&StdFs, &plugins_dir, record_known.then_some(&mut record));
    for id in &cleaned.restored {
        log(&format!("plugins: {id} was found set aside by a step that did not finish; put back"));
    }
    for id in &cleaned.pending {
        log(&format!("plugins: {id} is set aside and could not be put back; kept, and tried again at the next start"));
    }
    for why in &unknown {
        log(&format!("plugins: {why} could not be read; what needs it is left for the next start"));
    }
    if cleaned.removed > 0 || cleaned.left > 0 {
        log(&format!("plugins: {} leftover(s) of unfinished steps removed, {} left for the next start", cleaned.removed, cleaned.left));
    }
    for id in &forgotten {
        log(&format!("plugins: the settings of {id} forgotten: its folder is gone"));
    }
    for id in &recorded {
        log(&format!("plugins: {id} given settings of its own installation: {} had none for it", record::FILE));
    }
    for id in &enabled_again {
        log(&format!("plugins: {id} taken off {}: its folder is gone", install::DISABLED));
    }
    let disabled = read_disabled(&StdFs, &plugins_dir);
    for f in &found {
        if let Err(why) = &f.plugin {
            log(&format!("plugins: {} does not load: {why}", f.id));
        }
    }
    log(&format!(
        "plugins: {} installed, 允许连接插件商店 {}, network {}, key {}",
        found.len(),
        if record.store_allowed { "on" } else { "off" },
        if releases.is_some() { "to the plug-in repository" } else { "none" },
        if key.is_some() { "present" } else { "none" }
    ));
    let live = Live {
        releases,
        user_agent: ft_update_core::manifest::user_agent(version),
        key,
        plugins_dir,
        record_file,
        record,
        record_known,
        record_unsaved: false,
        found,
        disabled,
        index: None,
        index_failed: None,
        job: None,
        line: String::new(),
        hwnd: hwnd.0 as isize,
        mailbox: Arc::new(Mutex::new(Vec::new())),
        worker: None,
        job_stop: Arc::new(AtomicBool::new(false)),
        cancel: Arc::new(AtomicBool::new(false)),
    };
    LIVE.with(|l| *l.borrow_mut() = Some(live));
    if !forgotten.is_empty() || !recorded.is_empty() {
        save_record();
    }
}

fn with_live<R>(f: impl FnOnce(&mut Live) -> R) -> Option<R> {
    LIVE.with(|l| l.borrow_mut().as_mut().map(f))
}

/// `plugins.json` written whole, through the same disk as the steps ([`install::write_record`]); never over a file
/// that could not be read at the start. A failure is kept for the pages' line.
fn save_record() -> bool {
    let Some((file, record, known)) = with_live(|l| (l.record_file.clone(), l.record.clone(), l.record_known)) else { return false };
    let ok = known && install::write_record(&StdFs, &file, &record).is_ok();
    if !ok {
        log(&format!("plugins: {} not written{}", record::FILE, if known { "" } else { ": it could not be read at the start" }));
    }
    with_live(|l| l.record_unsaved = !ok);
    ok
}

/// The plug-ins and the list of plug-ins turned off read again; what cannot be read keeps what was read before.
fn rescan() {
    rescan_with(&StdFs);
}

fn rescan_with(fs: &dyn Fs) {
    with_live(|l| {
        match install::scan(fs, &l.plugins_dir) {
            Ok(found) => l.found = found,
            Err(e) => log(&format!("plugins: the plug-ins folder could not be read ({e}); the pages keep what they showed")),
        }
        if let Some(d) = read_disabled(fs, &l.plugins_dir) {
            l.disabled = Some(d);
        }
    });
}

/// 停用 (`on` false) or 启用 of an installed plug-in: `plugins/disabled.txt` written whole; a write that fails leaves
/// the plug-in as it was and says so. The list as written is what the pages show, even if the reread after it fails.
fn set_enabled(fs: &dyn Fs, id: &str, on: bool) {
    if !on {
        withdraw(id);
    }
    let result = with_live(|l| l.found.iter().any(|f| f.id == id).then(|| install::set_disabled(fs, &l.plugins_dir, id, !on))).flatten();
    match result {
        Some(Ok(list)) => {
            log(&format!("plugins: {id} {}", if on { "enabled" } else { "disabled" }));
            with_live(|l| {
                l.disabled = Some(list);
                l.line.clear();
            });
        }
        Some(Err(e)) => {
            log(&format!("plugins: {} not written ({e}); {id} stays as it was", install::DISABLED));
            with_live(|l| l.line = text::NOT_SAVED.to_string());
        }
        None => {}
    }
    rescan_with(fs);
    installed_changed();
}

/// What the threads brought back, applied; [`WM_PLUGINS`]'s body, and part of every mailbox drain.
pub(super) fn drain() {
    let arrived: Vec<Arrived> = with_live(|l| std::mem::take(&mut *l.mailbox.lock().unwrap_or_else(|e| e.into_inner()))).unwrap_or_default();
    for a in arrived {
        match a {
            Arrived::Index(result) => {
                with_live(|l| {
                    l.job = None;
                    // A fetch that was stopped (the pages left, the switch turned off) is dropped, whatever it brought.
                    let result = if l.job_stop.load(Ordering::SeqCst) { Err(FetchFailure::Cancelled) } else { result };
                    match &result {
                        Ok(index) => log(&format!("plugins: index fetched and verified: {} plug-in(s)", index.plugins.len())),
                        Err(FetchFailure::Cancelled) => log("plugins: the index fetch was stopped"),
                        Err(why) => log(&format!("plugins: the index was not taken: {why:?}{}", if l.index.is_some() { "; the last list stays" } else { "" })),
                    }
                    take_index(&mut l.index, &mut l.index_failed, result, now_secs());
                });
            }
            Arrived::Package(id, result) => {
                let (name, stopped) = with_live(|l| {
                    let name = match &l.job {
                        Some(Job::Install { name, .. }) => name.clone(),
                        _ => id.clone(),
                    };
                    (name, l.job_stop.load(Ordering::SeqCst) || !l.record.store_allowed)
                })
                .unwrap_or_default();
                match result {
                    // The switch was turned off while the package came: nothing of it is installed, even whole.
                    _ if stopped => {
                        log(&format!("plugins: the download of {id} was stopped; nothing installed"));
                        with_live(|l| l.line = text::DOWNLOAD_STOPPED.to_string());
                    }
                    Ok(package) => install_package(&package, &name),
                    Err(line) => {
                        log(&format!("plugins: {id} not installed: {line}"));
                        with_live(|l| l.line = line);
                    }
                }
                with_live(|l| l.job = None);
            }
        }
        changed();
    }
}

/// A fetch's result into the state: a verified index replaces the one in hand and clears the failure; a failure is
/// kept beside the index in hand (which stays shown); a stopped fetch changes nothing.
fn take_index(index: &mut Option<(Index, u64)>, failed: &mut Option<FetchFailure>, result: Result<Index, FetchFailure>, now: u64) {
    match result {
        Ok(i) => {
            *index = Some((i, now));
            *failed = None;
        }
        Err(FetchFailure::Cancelled) => {}
        Err(why) => *failed = Some(why),
    }
}

/// The index as the pages show it.
fn index_now(fetching: bool, index: &Option<(Index, u64)>, failed: &Option<FetchFailure>, now: u64) -> IndexNow {
    match (fetching, index, failed) {
        (true, _, _) => IndexNow::Fetching,
        (_, Some((i, at)), failed) => IndexNow::Ready { entries: i.plugins.clone(), age_secs: now.saturating_sub(*at), refresh_failed: failed.as_ref().map(FetchFailure::line) },
        (_, None, Some(f)) => IndexNow::Failed(f.line()),
        (_, None, None) => IndexNow::NotFetched,
    }
}

/// A verified package written into the plug-ins folder, the record given the plug-in (an update keeps its settings;
/// another installation does not take over the settings of one removed: [`install::install_recorded`]), the pages
/// told.
fn install_package(package: &Package, name: &str) {
    let had = with_live(|l| l.found.iter().any(|f| f.id == package.plugin.id && f.plugin.is_ok())).unwrap_or(false);
    withdraw(&package.plugin.id);
    let result = with_live(|l| install::install_recorded(&StdFs, &l.plugins_dir, &mut l.record, package, &nonce())).unwrap_or_else(|| Err(install::Failure::Folder("no state".into())));
    match result {
        Ok(_) => {
            let v = package.plugin.version;
            log(&format!("plugins: {} {} installed", package.plugin.id, v));
            with_live(|l| l.line = if had { text::updated(name, &v) } else { text::installed(name, &v) });
            save_record();
        }
        Err(e) => {
            log(&format!("plugins: {} not installed: {e}", package.plugin.id));
            with_live(|l| l.line = text::install_failed(&e.to_string()));
        }
    }
    rescan();
    installed_changed();
}

/// A step of the store's changed the installed plug-ins (installed, updated, removed, switched off or on, keywords
/// saved): the input window reads them again ([`super::plugins_changed`]), so its rows and an open panel follow with
/// no restart. The unit tests count the calls instead (the flag it sets is the whole process's).
fn installed_changed() {
    #[cfg(not(test))]
    super::plugins_changed();
    #[cfg(test)]
    INSTALLED_CHANGED.with(|c| c.set(c.get() + 1));
}

#[cfg(test)]
thread_local! {
    /// The unit tests' count of [`installed_changed`] on this thread.
    static INSTALLED_CHANGED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// The unit tests' stand-in for the input window in [`withdraw`].
    static WITHDRAW: std::cell::RefCell<Option<WithdrawHook>> = std::cell::RefCell::new(None);
}

/// The unit tests' stand-in for the input window's withdraw.
#[cfg(test)]
type WithdrawHook = Box<dyn FnMut(&str)>;

/// A step of the store's is about to change plug-in `id` on disk (install or update, removal, 停用): before it
/// does, on the window's thread, the input window stops the plug-in's open panel and withholds its rows until the
/// plug-ins are read again ([`Plugins::withdraw`]). The unit tests call their stand-in instead.
fn withdraw(id: &str) {
    #[cfg(not(test))]
    super::gui::withdraw_plugin(id);
    #[cfg(test)]
    WITHDRAW.with(|w| {
        if let Some(f) = w.borrow_mut().as_mut() {
            f(id);
        }
    });
}

/// The pages follow the state, and a test build writes it.
fn changed() {
    settings::plugins_changed();
    super::write_test_state();
}

/// On the thread: the result into the mailbox, then a post to the window; a failed post is picked up by the next
/// mailbox drain. A result after exit is dropped.
fn deliver(mailbox: &Mutex<Vec<Arrived>>, cancel: &AtomicBool, hwnd: isize, arrived: Arrived) {
    if cancel.load(Ordering::SeqCst) {
        return;
    }
    mailbox.lock().unwrap_or_else(|e| e.into_inner()).push(arrived);
    // SAFETY: posting a message with no pointers to the launcher window.
    let _ = unsafe { PostMessageW(Some(HWND(hwnd as *mut _)), WM_PLUGINS, WPARAM(0), LPARAM(0)) };
}

/// A new step's stop, kept so that leaving the pages or the exit can set it.
fn new_stop(l: &mut Live) -> Arc<AtomicBool> {
    l.job_stop = Arc::new(AtomicBool::new(false));
    l.job_stop.clone()
}

/// Whether a network step may start: the switch on, an address and a key, no step under way. The line says why not.
fn may_connect(l: &mut Live) -> bool {
    if l.job.is_some() {
        l.line = text::BUSY.to_string();
        return false;
    }
    if !l.record.store_allowed {
        l.line = text::STORE_OFF.to_string();
        return false;
    }
    if l.releases.is_none() {
        l.line = text::DEV_BUILD.to_string();
        return false;
    }
    if l.key.is_none() {
        l.line = text::NO_KEY.to_string();
        return false;
    }
    true
}

fn spawn(name: &str, work: impl FnOnce() + Send + 'static) {
    match std::thread::Builder::new().name(name.into()).spawn(work) {
        Ok(handle) => {
            with_live(|l| {
                if let Some(old) = l.worker.take() {
                    if old.is_finished() {
                        let _ = old.join();
                    }
                }
                l.worker = Some(handle);
            });
        }
        Err(e) => {
            log(&format!("plugins: the {name} thread could not start ({e})"));
            with_live(|l| {
                l.job = None;
                l.line = text::UNREACHABLE.to_string();
            });
        }
    }
}

/// The index on a thread of its own.
fn start_index() {
    let Some((releases, agent, key, mailbox, cancel, stop, hwnd)) = with_live(|l| {
        if !may_connect(l) {
            return None;
        }
        let (releases, key) = (l.releases.clone()?, l.key?);
        l.job = Some(Job::Index);
        l.line.clear();
        Some((releases, l.user_agent.clone(), key, l.mailbox.clone(), l.cancel.clone(), new_stop(l), l.hwnd))
    })
    .flatten() else {
        return;
    };
    log("plugins: fetching the index");
    spawn("ft-plugins-index", move || {
        let get = |url: &str, limit: usize| guarded_get(url, &agent, limit, &releases, &stop);
        let result = fetch_index(&get, &releases, &key);
        deliver(&mailbox, &cancel, hwnd, Arrived::Index(result));
    });
}

/// The package of the index entry `id` at `version` (the one the page showed and the person agreed to) on a thread of
/// its own; installed when it comes back verified. An index that lists another version now is not installed from.
fn start_install(id: &str, version: Version) {
    let Some((entry, releases, agent, mailbox, cancel, stop, hwnd)) = with_live(|l| {
        if !may_connect(l) {
            return None;
        }
        let Some(entry) = l.index.as_ref().and_then(|(i, _)| i.plugins.iter().find(|e| e.id == id)).cloned() else {
            l.line = text::NOT_LISTED.to_string();
            return None;
        };
        if entry.version != version {
            l.line = text::LIST_CHANGED.to_string();
            return None;
        }
        if !entry.runnable() {
            l.line = text::NEEDS_NEWER.to_string();
            return None;
        }
        let releases = l.releases.clone()?;
        l.job = Some(Job::Install { id: entry.id.clone(), name: entry.name.clone() });
        l.line.clear();
        Some((entry, releases, l.user_agent.clone(), l.mailbox.clone(), l.cancel.clone(), new_stop(l), l.hwnd))
    })
    .flatten() else {
        return;
    };
    log(&format!("plugins: fetching {} {} ({} bytes)", entry.id, entry.version, entry.size));
    spawn("ft-plugins-package", move || {
        let get = |url: &str, limit: usize| guarded_get(url, &agent, limit, &releases, &stop);
        let result = fetch_package(&get, &entry).map(Box::new);
        deliver(&mailbox, &cancel, hwnd, Arrived::Package(entry.id.clone(), result));
    });
}

/// The plug-in taken out: its folder renamed away first (the commit: a rename that fails changes nothing and says
/// so), then its settings, then the renamed folder removed, or left for the next start if a file of it is held
/// ([`install::remove_recorded`]).
fn remove(id: &str) {
    if with_live(|l| l.job.is_none()).unwrap_or(false) {
        withdraw(id);
    }
    let Some(result) = with_live(|l| {
        if l.job.is_some() {
            l.line = text::BUSY.to_string();
            return None;
        }
        let name = l.found.iter().find(|f| f.id == id).and_then(|f| f.plugin.as_ref().ok()).map(|p| p.name.clone()).unwrap_or_else(|| id.to_string());
        Some((install::remove_recorded(&StdFs, &l.plugins_dir, &mut l.record, id, &nonce()), name))
    })
    .flatten() else {
        return;
    };
    let (result, name) = result;
    match result {
        Ok(how) => {
            log(&format!(
                "plugins: {id} removed{}",
                match how {
                    Removed::Absent => " (its folder was already gone)",
                    Removed::Gone => "",
                    Removed::Deferred => "; some of its files are held and go at the next start",
                }
            ));
            with_live(|l| l.line = text::removed(&name));
            save_record();
        }
        Err(e) => {
            log(&format!("plugins: {id} not removed: {e}"));
            with_live(|l| l.line = text::remove_failed(&e.to_string()));
        }
    }
    rescan();
    installed_changed();
}

/// The 插件 pages were left (another page, or the window closed): an index fetch under way sends no further request
/// and its result is dropped. A package being fetched for an install the person confirmed goes on (turning
/// 允许连接插件商店 off stops it: [`store_switch_apply`]).
pub(super) fn leave() {
    with_live(|l| {
        if l.job == Some(Job::Index) {
            l.job_stop.store(true, Ordering::SeqCst);
            log("plugins: the pages were left; the index fetch stops");
        }
    });
}

/// At exit: a transfer's result is dropped and its thread given [`STOP_WITHIN`] to end.
pub(super) fn stop() {
    let Some((cancel, job_stop, worker)) = with_live(|l| (l.cancel.clone(), l.job_stop.clone(), l.worker.take())) else { return };
    cancel.store(true, Ordering::SeqCst);
    job_stop.store(true, Ordering::SeqCst);
    if let Some(handle) = worker {
        let until = Instant::now() + STOP_WITHIN;
        while !handle.is_finished() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
        if handle.is_finished() {
            let _ = handle.join();
        } else {
            log("plugins: a transfer did not stop in time; left to the process's end");
        }
    }
}

const STOP_WITHIN: Duration = Duration::from_secs(2);

// ------------------------------------------------------------------------------------------------ the pages' hooks

/// The installed plug-ins as the pages show them: the ones that load, and apart from them the folders that do not
/// (no version, nothing to enable; each with the index's entry under its id, what 重新安装 would install).
fn installed_now(l: &Live) -> (Vec<InstalledNow>, Vec<BrokenNow>) {
    let index = l.index.as_ref().map(|(i, _)| i.plugins.as_slice()).unwrap_or(&[]);
    let (mut loaded, mut broken) = (Vec::new(), Vec::new());
    for f in &l.found {
        match &f.plugin {
            Ok(p) => {
                let s = l.record.settings(&f.id);
                loaded.push(InstalledNow {
                    id: p.id.clone(),
                    name: p.name.clone(),
                    version: p.version,
                    author: p.author.clone(),
                    description: p.description.clone(),
                    keywords: s.keywords.clone().unwrap_or_else(|| p.keywords.clone()),
                    custom_keywords: s.keywords.is_some(),
                    enabled: l.disabled.as_ref().map(|d| !d.contains(&f.id)),
                    files: p.files,
                    net: p.net.clone(),
                    update: ft_plugin_store::catalog::update_for(p, index).cloned(),
                });
            }
            Err(why) => broken.push(BrokenNow { id: f.id.clone(), why: why.clone(), entry: index.iter().find(|e| e.id == f.id).cloned() }),
        }
    }
    (loaded, broken)
}

fn now_of(l: &Live) -> PluginsNow {
    let offline = if l.releases.is_none() {
        Some(text::DEV_BUILD.to_string())
    } else if l.key.is_none() {
        Some(text::NO_KEY.to_string())
    } else {
        None
    };
    let index = index_now(l.job == Some(Job::Index), &l.index, &l.index_failed, now_secs());
    let busy = match &l.job {
        Some(Job::Index) => Some(text::LOADING.to_string()),
        Some(Job::Install { name, .. }) => Some(text::downloading(name)),
        None => None,
    };
    let mut notes: Vec<&str> = Vec::new();
    if !l.record_known {
        notes.push(text::RECORD_UNKNOWN);
    } else if l.record_unsaved {
        notes.push(text::RECORD_NOT_SAVED);
    }
    if l.disabled.is_none() && l.found.iter().any(|f| f.plugin.is_ok()) {
        notes.push(text::STATE_UNKNOWN);
    }
    if !l.line.is_empty() {
        notes.push(&l.line);
    }
    let line = notes.join(" ");
    let (installed, broken) = installed_now(l);
    PluginsNow { shot: super::shot::launcher::status(), store_allowed: l.record.store_allowed, offline, index, installed, broken, busy, line }
}

/// The pages: the values as they stand; `None` before [`start`].
pub(super) fn current() -> Option<PluginsNow> {
    with_live(|l| now_of(l))
}

/// The pages: one act. The answer is the values after it; a step that goes to the network reports later.
pub(super) fn act(a: PluginsAct) -> PluginsNow {
    match a {
        PluginsAct::Shot(on) => super::shot::launcher::switch(on),
        PluginsAct::Refresh => start_index(),
        PluginsAct::Install { id, version } => start_install(&id, version),
        PluginsAct::Remove(id) => remove(&id),
        PluginsAct::Enable(id, on) => set_enabled(&StdFs, &id, on),
        PluginsAct::Keywords(id, keywords) => {
            // Keywords that are the manifest's own are no choice of the person's: they stay the default, and follow
            // the manifest when an update changes it.
            // Bound to the installation on disk: a mark that cannot be read sets nothing, and says to try again. With
            // `plugins.json` unknown nothing is set either, since nothing can be written.
            let result = with_live(|l| {
                if !l.record_known {
                    return Err(text::NOT_SAVED.to_string());
                }
                let manifest_keywords = l.found.iter().find(|f| f.id == id).and_then(|f| f.plugin.as_ref().ok()).map(|p| p.keywords.clone());
                let keywords = keywords.filter(|k| Some(k) != manifest_keywords.as_ref());
                install::set_keywords(&StdFs, &l.plugins_dir, &mut l.record, &id, keywords).map_err(|e| {
                    log(&format!("plugins: keywords of {id} not set: {e:?}"));
                    match e {
                        install::KeywordsFailure::Refused(_) => text::KEYWORDS_REFUSED.to_string(),
                        install::KeywordsFailure::Unknown(_) => text::KEYWORDS_LATER.to_string(),
                        install::KeywordsFailure::Absent => text::NOT_SAVED.to_string(),
                    }
                })
            })
            .unwrap_or_else(|| Err(text::NOT_SAVED.to_string()));
            match result {
                Ok(()) => {
                    with_live(|l| l.line.clear());
                    log(&format!("plugins: keywords of {id} changed"));
                    save_record();
                    installed_changed();
                }
                Err(line) => {
                    with_live(|l| l.line = line);
                }
            }
        }
    }
    super::write_test_state();
    current().unwrap_or(PluginsNow { shot: super::shot::launcher::status(), store_allowed: true, offline: Some(text::DEV_BUILD.into()), index: IndexNow::NotFetched, installed: Vec::new(), broken: Vec::new(), busy: None, line: String::new() })
}

/// The 常规 page: the switch as stored; `None` before [`start`].
pub(super) fn store_switch_current() -> Option<bool> {
    with_live(|l| l.record.store_allowed)
}

/// The 常规 page: the switch clicked. The record is written first; a write that fails leaves the switch as it was.
/// Turned off, it stops the step under way, the index or a package: no request after this, and its result dropped.
pub(super) fn store_switch_apply(on: bool) -> Result<bool, String> {
    let Some(was) = store_switch_current() else { return Err(text::NOT_SAVED.to_string()) };
    with_live(|l| l.record.store_allowed = on);
    if !save_record() {
        with_live(|l| l.record.store_allowed = was);
        return Err(text::NOT_SAVED.to_string());
    }
    log(&format!("plugins: 允许连接插件商店 {}", if on { "on" } else { "off" }));
    if !on {
        with_live(|l| {
            if l.job.is_some() {
                l.job_stop.store(true, Ordering::SeqCst);
                log("plugins: the step under way stops");
            }
        });
    }
    changed();
    Ok(on)
}

/// Test builds only: `plugins\t<switch>\t<index>\t<job>\t<line>` and one `plugin\t<id>\t<version>\t<enabled>\t<keywords>`
/// per installed plug-in, `<enabled>` being `on`, `off` or `unknown` (`plugin\t<id>\t-\tbroken\t` for a folder that
/// does not load).
#[cfg(feature = "desktop-tests")]
pub(super) fn test_lines() -> String {
    let esc = |v: &str| v.replace('\\', "\\\\").replace('\t', "\\t").replace('\n', "\\n").replace('\r', "\\r");
    with_live(|l| {
        let now = now_of(l);
        let index = match &now.index {
            IndexNow::NotFetched => "none".to_string(),
            IndexNow::Fetching => "fetching".to_string(),
            IndexNow::Ready { entries, refresh_failed: None, .. } => format!("ready:{}", entries.len()),
            IndexNow::Ready { entries, refresh_failed: Some(_), .. } => format!("stale:{}", entries.len()),
            IndexNow::Failed(_) => "failed".to_string(),
        };
        let mut out = format!("plugins\t{}\t{index}\t{}\t{}\n", if now.store_allowed { "on" } else { "off" }, if now.busy.is_some() { "busy" } else { "idle" }, esc(&now.line));
        for p in &now.installed {
            out.push_str(&format!("plugin\t{}\t{}\t{}\t{}\n", p.id, p.version, match p.enabled {
                Some(true) => "on",
                Some(false) => "off",
                None => "unknown",
            }, esc(&p.keywords.join(" "))));
        }
        for b in &now.broken {
            out.push_str(&format!("plugin\t{}\t-\tbroken\t\n", b.id));
        }
        out
    })
    .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ft_plugin_core::manifest::{self, Manifest, Permissions};
    use ft_update_win::crypto::KeyPair;
    use std::collections::HashMap;

    const R: &str = "http://127.0.0.1:1/r";

    fn manifest() -> Manifest {
        Manifest {
            api: ft_plugin_core::API,
            id: "echo".into(),
            name: "Echo".into(),
            version: "0.1.0".into(),
            author: "FinalTools".into(),
            description: "Shows the files you drop on it.".into(),
            keywords: vec!["echo".into()],
            entry: "echo.wasm".into(),
            permissions: Permissions::default(),
            icon: None,
        }
    }

    fn package(m: &Manifest) -> Vec<u8> {
        let text = manifest::encode(m);
        ft_plugin_store::zip::write(&[(manifest::FILE, text.as_bytes()), (&m.entry, b"\0asm\x01\0\0\0")], true)
    }

    fn entry_of(m: &Manifest, bytes: &[u8]) -> index::EntryFile {
        index::EntryFile {
            id: m.id.clone(),
            name: m.name.clone(),
            version: m.version.clone(),
            author: m.author.clone(),
            description: m.description.clone(),
            api: m.api,
            keywords: m.keywords.clone(),
            permissions: m.permissions.clone(),
            icon: None,
            package: index::PackageFile { url: format!("{R}/download/echo-v{}/echo.zip", m.version), size: bytes.len() as u64, sha256: ft_update_core::hex::encode(&ft_update_win::crypto::sha256(bytes).unwrap()) },
        }
    }

    /// A server in memory: addresses to (status, body).
    fn server(files: HashMap<String, (u32, Vec<u8>)>) -> impl Fn(&str, usize) -> Result<Response, FetchError> {
        move |url, limit| match files.get(url) {
            Some((200, body)) if body.len() > limit => Err(FetchError::TooLarge),
            Some((status, body)) => Ok(Response { status: *status, body: if *status == 200 { body.clone() } else { Vec::new() } }),
            None => Ok(Response { status: 404, body: Vec::new() }),
        }
    }

    fn signed(pair: &KeyPair, index_text: &str) -> HashMap<String, (u32, Vec<u8>)> {
        let hash = ft_update_win::crypto::sha256(index_text.as_bytes()).unwrap();
        let sig = pair.sign(&hash).unwrap();
        let mut files = HashMap::new();
        files.insert(index::index_url(R), (200, index_text.as_bytes().to_vec()));
        files.insert(index::signature_url(R), (200, index::encode_signature(&sig).into_bytes()));
        files
    }

    #[test]
    fn the_index_is_taken_only_signed_by_the_key_and_well_formed() {
        let pair = KeyPair::generate().unwrap();
        let key = pair.public().unwrap();
        let m = manifest();
        let bytes = package(&m);
        let text = index::encode(&index::File { v: 1, generated: 7, plugins: vec![entry_of(&m, &bytes)] });
        let files = signed(&pair, &text);
        let got = fetch_index(&server(files.clone()), R, &key).unwrap();
        assert_eq!(got.plugins.len(), 1);
        assert_eq!(got.plugins[0].id, "echo");
        // Another key.
        let other = KeyPair::generate().unwrap().public().unwrap();
        assert!(matches!(fetch_index(&server(files.clone()), R, &other), Err(FetchFailure::Unverifiable(_))));
        // The index changed by a byte under the signature.
        let mut tampered = files.clone();
        tampered.get_mut(&index::index_url(R)).unwrap().1 = text.replace("\"generated\": 7", "\"generated\": 8").into_bytes();
        assert!(matches!(fetch_index(&server(tampered), R, &key), Err(FetchFailure::Unverifiable(_))));
        // A signature file that is not one.
        let mut bad_sig = files.clone();
        bad_sig.get_mut(&index::signature_url(R)).unwrap().1 = b"not base64!".to_vec();
        assert!(matches!(fetch_index(&server(bad_sig), R, &key), Err(FetchFailure::Unverifiable(_))));
        // No signature file; no index.
        let mut no_sig = files.clone();
        no_sig.remove(&index::signature_url(R));
        assert_eq!(fetch_index(&server(no_sig), R, &key), Err(FetchFailure::Http(404)));
        assert_eq!(fetch_index(&server(HashMap::new()), R, &key), Err(FetchFailure::Http(404)));
        // A signed index whose shape is off (a package address outside the repository).
        let off = text.replace(R, "https://evil.example/r");
        assert!(matches!(fetch_index(&server(signed(&pair, &off)), R, &key), Err(FetchFailure::Unverifiable(_))));
        // The network.
        let down = |_: &str, _: usize| Err(FetchError::Send("no network".into()));
        assert!(matches!(fetch_index(&down, R, &key), Err(FetchFailure::Unreachable(_))));
        let status = |_: &str, _: usize| Ok(Response { status: 503, body: Vec::new() });
        assert_eq!(fetch_index(&status, R, &key), Err(FetchFailure::Http(503)));
        let huge = |_: &str, _: usize| Err(FetchError::TooLarge);
        assert!(matches!(fetch_index(&huge, R, &key), Err(FetchFailure::Unverifiable(_))));
    }

    #[test]
    fn a_stop_while_the_index_is_fetched_sends_no_request_for_the_signature() {
        let pair = KeyPair::generate().unwrap();
        let key = pair.public().unwrap();
        let m = manifest();
        let text = index::encode(&index::File { v: 1, generated: 7, plugins: vec![entry_of(&m, &package(&m))] });
        let files = signed(&pair, &text);
        let serve = server(files);
        // The getter as the real one behaves: a stopped step's request is refused before it is sent. The pages are
        // left while the index is coming.
        let stop = AtomicBool::new(false);
        let sent = std::cell::RefCell::new(Vec::<String>::new());
        let get = |url: &str, limit: usize| {
            if stop.load(Ordering::SeqCst) {
                return Err(FetchError::Cancelled);
            }
            sent.borrow_mut().push(url.to_string());
            stop.store(true, Ordering::SeqCst);
            serve(url, limit)
        };
        assert_eq!(fetch_index(&get, R, &key), Err(FetchFailure::Cancelled));
        assert_eq!(*sent.borrow(), [index::index_url(R)], "the signature was never asked for");
        // A redirect off GitHub is a list not believed.
        let off = |_: &str, _: usize| Err(FetchError::Redirect("https://evil.example/x".into()));
        assert!(matches!(fetch_index(&off, R, &key), Err(FetchFailure::Unverifiable(_))));
        let off = |_: &str, _: usize| Err(FetchError::Redirect("https://evil.example/x".into()));
        assert_eq!(fetch_package(&off, &index::decode(&text, R).unwrap().plugins[0]), Err(text::DOWNLOAD_FAILED.to_string()));
    }

    #[test]
    fn a_failed_refresh_keeps_the_list_in_hand_and_says_so() {
        let pair = KeyPair::generate().unwrap();
        let m = manifest();
        let text = index::encode(&index::File { v: 1, generated: 7, plugins: vec![entry_of(&m, &package(&m))] });
        let got = fetch_index(&server(signed(&pair, &text)), R, &pair.public().unwrap()).unwrap();
        let (mut index, mut failed) = (None, None);
        assert_eq!(index_now(false, &index, &failed, 100), IndexNow::NotFetched);
        // The first fetch fails: nothing in hand, the failure shown alone.
        take_index(&mut index, &mut failed, Err(FetchFailure::Unreachable("down".into())), 100);
        assert_eq!(index_now(false, &index, &failed, 100), IndexNow::Failed(text::UNREACHABLE.into()));
        // One succeeds.
        take_index(&mut index, &mut failed, Ok(got.clone()), 100);
        assert_eq!(index_now(false, &index, &failed, 130), IndexNow::Ready { entries: got.plugins.clone(), age_secs: 30, refresh_failed: None });
        // A refresh fails: the list stays, with the failure beside it; it is not a plain Ready.
        take_index(&mut index, &mut failed, Err(FetchFailure::Http(503)), 200);
        assert_eq!(index_now(false, &index, &failed, 200), IndexNow::Ready { entries: got.plugins.clone(), age_secs: 100, refresh_failed: Some(text::http(503)) });
        // A stopped fetch changes nothing; a fetch under way shows as such.
        take_index(&mut index, &mut failed, Err(FetchFailure::Cancelled), 300);
        assert_eq!(index_now(false, &index, &failed, 200), IndexNow::Ready { entries: got.plugins.clone(), age_secs: 100, refresh_failed: Some(text::http(503)) });
        assert_eq!(index_now(true, &index, &failed, 200), IndexNow::Fetching);
        // The next good fetch clears the failure.
        take_index(&mut index, &mut failed, Ok(got.clone()), 400);
        assert_eq!(index_now(false, &index, &failed, 400), IndexNow::Ready { entries: got.plugins, age_secs: 0, refresh_failed: None });
    }

    #[test]
    fn a_redirect_is_followed_to_githubs_hosts_or_the_stores_own_server_only() {
        let github = ft_plugin_store::RELEASES;
        assert!(may_follow("https://objects.githubusercontent.com/a?b", github));
        assert!(may_follow("https://release-assets.githubusercontent.com/a", github));
        assert!(may_follow("https://github.com/finalseries/FinalTools-plugins/releases/download/t/f.zip", github));
        assert!(!may_follow("https://evil.example/a", github));
        assert!(!may_follow("http://github.com/a", github));
        assert!(!may_follow("https://github.com.evil.example/a", github));
        // A test build's loopback server: its own origin, and nothing else on loopback.
        let local = "http://127.0.0.1:4567/r";
        assert!(may_follow("http://127.0.0.1:4567/r/download/t/f.zip", local));
        assert!(may_follow("http://127.0.0.1:4567/other", local));
        assert!(!may_follow("http://127.0.0.1:4568/r", local));
        assert!(!may_follow("http://127.0.0.1:45670/r", local));
        assert!(!may_follow("https://evil.example/a", local));
        assert!(!may_follow("https://127.0.0.1:4567/r", local), "another scheme");
        assert!(!may_follow("http://user@127.0.0.1:4567/r", local), "what the parser refuses");
        assert!(!may_follow("http://127.0.0.1:4567/r#f", local), "what the parser refuses");
    }

    /// The app's state as `start` makes it, over a temporary folder, pointed at `releases`, with `index` in hand.
    fn live_at(dir: &Path, releases: &str, index: Index) -> Live {
        let _ = std::fs::remove_dir_all(dir);
        std::fs::create_dir_all(dir).unwrap();
        Live {
            releases: Some(releases.to_string()),
            user_agent: "FinalTools/0.0.0".into(),
            key: Some([0; 64]),
            plugins_dir: install::folder(dir),
            record_file: dir.join(record::FILE),
            record: Record::default(),
            record_known: true,
            record_unsaved: false,
            found: Vec::new(),
            disabled: Some(Vec::new()),
            index: Some((index, 0)),
            index_failed: None,
            job: None,
            line: String::new(),
            hwnd: 0,
            mailbox: Arc::new(Mutex::new(Vec::new())),
            worker: None,
            job_stop: Arc::new(AtomicBool::new(false)),
            cancel: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Until the step's thread delivered, then its result applied.
    fn wait_and_drain() {
        let until = Instant::now() + Duration::from_secs(20);
        while with_live(|l| l.mailbox.lock().unwrap().is_empty()).unwrap() {
            assert!(Instant::now() < until, "the step never came back");
            std::thread::sleep(Duration::from_millis(10));
        }
        drain();
        if let Some(h) = with_live(|l| l.worker.take()).flatten() {
            h.join().unwrap();
        }
    }

    /// 允许连接插件商店 turned off while a package is coming (the server holds its answer until the switch is off):
    /// no request after it, nothing installed, the line says the download stopped. The same download with the switch
    /// left on installs. And a step whose result came whole before the stop is dropped all the same, a package or the
    /// index.
    #[test]
    fn turning_the_switch_off_stops_a_package_download_and_installs_nothing() {
        use std::io::{Read, Write};
        use std::sync::mpsc;
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let releases = format!("http://127.0.0.1:{}/r", listener.local_addr().unwrap().port());
        let m = manifest();
        let bytes = package(&m);
        let mut e = entry_of(&m, &bytes);
        e.package.url = e.package.url.replace(R, &releases);
        let index = index::decode(&index::encode(&index::File { v: 1, generated: 0, plugins: vec![e] }), &releases).unwrap();
        let version = index.plugins[0].version;
        // The server: each request logged and announced, its answer held until the test says go.
        let (asked_tx, asked_rx) = mpsc::channel::<String>();
        let (go_tx, go_rx) = mpsc::channel::<()>();
        let body = bytes.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                let path = String::from_utf8_lossy(&buf[..n]).split_whitespace().nth(1).unwrap_or("/").to_string();
                let _ = asked_tx.send(path);
                if go_rx.recv().is_err() {
                    return;
                }
                let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(&body);
            }
        });
        let dir = std::env::temp_dir().join(format!("ft-plugins-switch-{}", std::process::id()));
        let target = install::plugin_dir(&install::folder(&dir), "echo");

        // The switch left on: the package comes and is installed.
        LIVE.with(|l| *l.borrow_mut() = Some(live_at(&dir, &releases, index.clone())));
        go_tx.send(()).unwrap();
        act(PluginsAct::Install { id: "echo".into(), version });
        assert!(asked_rx.recv_timeout(Duration::from_secs(20)).unwrap().ends_with("/echo.zip"));
        wait_and_drain();
        assert!(target.join("plugin.json").exists(), "{:?}", with_live(|l| l.line.clone()));

        // Turned off while the answer is held: the step stops, and nothing more is asked.
        LIVE.with(|l| *l.borrow_mut() = Some(live_at(&dir, &releases, index.clone())));
        act(PluginsAct::Install { id: "echo".into(), version });
        assert!(asked_rx.recv_timeout(Duration::from_secs(20)).unwrap().ends_with("/echo.zip"));
        assert_eq!(store_switch_apply(false), Ok(false));
        assert!(with_live(|l| l.job_stop.load(Ordering::SeqCst)).unwrap(), "the package's stop is set");
        go_tx.send(()).unwrap();
        wait_and_drain();
        assert!(!target.exists(), "nothing installed");
        assert_eq!(with_live(|l| (l.job.clone(), l.line.clone(), l.record.store_allowed)).unwrap(), (None, text::DOWNLOAD_STOPPED.to_string(), false));
        assert_eq!(asked_rx.recv_timeout(Duration::from_millis(300)), Err(mpsc::RecvTimeoutError::Timeout), "no request after the stop");
        assert_eq!(act(PluginsAct::Install { id: "echo".into(), version }).line, text::STORE_OFF, "and none started while off");

        // A package that came whole before the switch was turned off: dropped all the same.
        let whole = package::read(&bytes).unwrap();
        LIVE.with(|l| *l.borrow_mut() = Some(live_at(&dir, &releases, index.clone())));
        with_live(|l| l.job = Some(Job::Install { id: "echo".into(), name: "Echo".into() }));
        assert_eq!(store_switch_apply(false), Ok(false));
        with_live(|l| l.mailbox.lock().unwrap().push(Arrived::Package("echo".into(), Ok(Box::new(whole)))));
        drain();
        assert!(!target.exists());
        assert_eq!(with_live(|l| l.line.clone()).unwrap(), text::DOWNLOAD_STOPPED);
        // The index likewise: the list in hand stays as it was.
        let mut empty = index.clone();
        empty.plugins.clear();
        LIVE.with(|l| *l.borrow_mut() = Some(live_at(&dir, &releases, index.clone())));
        with_live(|l| l.job = Some(Job::Index));
        assert_eq!(store_switch_apply(false), Ok(false));
        with_live(|l| l.mailbox.lock().unwrap().push(Arrived::Index(Ok(empty))));
        drain();
        assert_eq!(with_live(|l| (l.job.clone(), l.index.as_ref().map(|(i, _)| i.plugins.len()))).unwrap(), (None, Some(1)));

        LIVE.with(|l| *l.borrow_mut() = None);
        drop(go_tx);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 停用 and 启用 are `plugins/disabled.txt`, one id a line, the file the plug-in panel reads: written whole, read
    /// back for the pages; a write that fails says so and changes nothing; 移除 takes the id off.
    #[test]
    fn enabling_and_disabling_write_the_list_the_panel_reads() {
        let dir = std::env::temp_dir().join(format!("ft-plugins-disabled-{}", std::process::id()));
        let index = index::decode(&index::encode(&index::File { v: 1, generated: 0, plugins: vec![] }), R).unwrap();
        LIVE.with(|l| *l.borrow_mut() = Some(live_at(&dir, R, index)));
        let plugins_dir = install::folder(&dir);
        let list = plugins_dir.join(install::DISABLED);
        let placed = with_live(|l| install::install_recorded(&StdFs, &l.plugins_dir, &mut l.record, &package::read(&package(&manifest())).unwrap(), "1")).unwrap();
        assert!(placed.is_ok());
        rescan();
        let shown = || act(PluginsAct::Refresh).installed.iter().map(|p| (p.id.clone(), p.enabled.unwrap())).collect::<Vec<_>>();
        with_live(|l| l.record.store_allowed = false);
        assert_eq!(shown(), [("echo".to_string(), true)]);
        act(PluginsAct::Enable("echo".into(), false));
        assert_eq!(std::fs::read_to_string(&list).unwrap(), "echo\n");
        assert_eq!(shown(), [("echo".to_string(), false)]);
        assert!(!plugins_dir.join("disabled.txt.tmp").exists());
        assert!(!std::fs::read_to_string(dir.join(record::FILE)).unwrap_or_default().contains("enabled"), "plugins.json holds no enabled bit");
        act(PluginsAct::Enable("echo".into(), true));
        assert_eq!(std::fs::read_to_string(&list).unwrap(), "");
        assert_eq!(shown(), [("echo".to_string(), true)]);
        // An id that is not installed: nothing written.
        act(PluginsAct::Enable("unit".into(), false));
        assert_eq!(std::fs::read_to_string(&list).unwrap(), "");
        // A write that fails (the temporary file's name taken by a folder): said, and nothing changes.
        std::fs::create_dir_all(plugins_dir.join("disabled.txt.tmp")).unwrap();
        assert_eq!(act(PluginsAct::Enable("echo".into(), false)).line, text::NOT_SAVED);
        assert_eq!((std::fs::read_to_string(&list).unwrap(), shown()), (String::new(), vec![("echo".to_string(), true)]));
        std::fs::remove_dir(plugins_dir.join("disabled.txt.tmp")).unwrap();
        // 移除 takes it off the list.
        act(PluginsAct::Enable("echo".into(), false));
        std::fs::write(&list, "echo\r\nother\r\n").unwrap();
        rescan();
        act(PluginsAct::Remove("echo".into()));
        assert_eq!(std::fs::read_to_string(&list).unwrap(), "other\n");
        assert!(shown().is_empty());
        LIVE.with(|l| *l.borrow_mut() = None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Review round 3: what cannot be read is unknown, never "not there". A list of plug-ins turned off that cannot
    /// be read keeps what was read before, or shows 状态未知 (never on) and turns nothing on or off; `plugins.json`
    /// that cannot be read is never written over, and the store stays off.
    #[test]
    fn a_list_or_a_record_that_cannot_be_read_is_unknown_and_never_written_over() {
        let dir = std::env::temp_dir().join(format!("ft-plugins-unknown-{}", std::process::id()));
        let index = index::decode(&index::encode(&index::File { v: 1, generated: 0, plugins: vec![] }), R).unwrap();
        LIVE.with(|l| *l.borrow_mut() = Some(live_at(&dir, R, index)));
        let plugins_dir = install::folder(&dir);
        let list = plugins_dir.join(install::DISABLED);
        with_live(|l| install::install_recorded(&StdFs, &l.plugins_dir, &mut l.record, &package::read(&package(&manifest())).unwrap(), "1")).unwrap().unwrap();
        with_live(|l| l.record.store_allowed = false);
        std::fs::write(&list, "echo\n").unwrap();
        rescan();
        let shown = || act(PluginsAct::Refresh).installed.iter().map(|p| p.enabled).collect::<Vec<_>>();
        assert_eq!(shown(), [Some(false)]);
        // The list cannot be read now (a folder in its place): what was read before stays.
        std::fs::remove_file(&list).unwrap();
        std::fs::create_dir_all(&list).unwrap();
        rescan();
        assert_eq!(shown(), [Some(false)], "the last list read");
        // Nothing read yet: 状态未知, said on the line; 启用 writes nothing.
        with_live(|l| l.disabled = None);
        rescan();
        let now = act(PluginsAct::Refresh);
        assert_eq!(now.installed[0].enabled, None);
        assert!(now.line.contains(text::STATE_UNKNOWN), "{:?}", now.line);
        assert_eq!(act(PluginsAct::Enable("echo".into(), true)).line, format!("{} {}", text::STATE_UNKNOWN, text::NOT_SAVED));
        assert!(list.is_dir());
        std::fs::remove_dir(&list).unwrap();
        rescan();
        assert_eq!(shown(), [Some(true)], "no list: nothing is off");
        // `plugins.json` that cannot be read (a folder in its place): unknown, the store off, never written over.
        let file = dir.join(record::FILE);
        std::fs::create_dir_all(&file).unwrap();
        let (r, known) = read_record(&file);
        assert!(!known && !r.store_allowed && r.plugins.is_empty());
        with_live(|l| (l.record, l.record_known) = (r, known));
        assert!(!save_record());
        assert!(file.is_dir(), "nothing written over it");
        assert_eq!(store_switch_apply(true), Err(text::NOT_SAVED.to_string()));
        assert_eq!(store_switch_current(), Some(false));
        assert!(act(PluginsAct::Refresh).line.starts_with(text::RECORD_UNKNOWN));
        std::fs::remove_dir(&file).unwrap();
        // None is the defaults, known.
        assert_eq!(read_record(&file), (Record::default(), true));
        LIVE.with(|l| *l.borrow_mut() = None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Review round 4, item 1: a `plugins.json` that is there and cannot be understood (not JSON, a format this build
    /// does not know) is unknown, as one that cannot be read: a start over a plug-in whose settings it would make
    /// leaves the file byte for byte, the store stays off, no save writes over it, and the page says so.
    #[test]
    fn a_record_that_cannot_be_understood_is_kept_byte_for_byte() {
        // Round 5: a byte that is not UTF-8 inside a keyword of an entry that names no installation; decoded with the
        // byte replaced it would be a known record, and the start would complete the entry and write over the file.
        let not_utf8: &[u8] = b"{\"v\":1,\"data\":{\"store_allowed\":false,\"plugins\":{\"echo\":{\"keywords\":[\"a\xffb\"]}}}}";
        let cases: [&[u8]; 4] = [b"{", b"{\"v\":99,\"data\":{\"store_allowed\":false,\"plugins\":{}}}", b"[1, 2]", not_utf8];
        for (n, bad) in cases.into_iter().enumerate() {
            let shown = String::from_utf8_lossy(bad);
            let dir = std::env::temp_dir().join(format!("ft-plugins-bad-record-{}-{n}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            let plugins_dir = install::folder(&dir);
            // A plug-in whose install was never written to `plugins.json`: a healthy start would record it.
            install::install(&StdFs, &plugins_dir, &package::read(&package(&manifest())).unwrap(), "1").unwrap();
            let file = dir.join(record::FILE);
            std::fs::write(&file, bad).unwrap();
            start("0.0.0", true, &dir, true, HWND::default());
            assert_eq!(std::fs::read(&file).unwrap(), bad, "{shown}: byte for byte after the start");
            assert_eq!(store_switch_current(), Some(false), "{shown}: the store stays off");
            let now = act(PluginsAct::Keywords("echo".into(), Some(vec!["mine".into()])));
            assert!(now.line.starts_with(text::RECORD_UNKNOWN), "{shown}: {:?}", now.line);
            assert_eq!(now.installed[0].keywords, manifest().keywords, "{shown}: nothing set");
            assert_eq!(store_switch_apply(true), Err(text::NOT_SAVED.to_string()));
            act(PluginsAct::Enable("echo".into(), false));
            assert_eq!(std::fs::read(&file).unwrap(), bad, "{shown}: byte for byte after the saves");
            LIVE.with(|l| *l.borrow_mut() = None);
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    /// Review round 4, item 2, in the app: keywords are saved bound to the installation on disk; while its mark
    /// cannot be read nothing is set and the page says to try again. The suggestion: what 停用 wrote is what the page
    /// shows, even when the list cannot be read again right after.
    #[test]
    fn keywords_are_bound_to_the_mark_and_a_written_list_is_shown() {
        let dir = std::env::temp_dir().join(format!("ft-plugins-keywords-{}", std::process::id()));
        let index = index::decode(&index::encode(&index::File { v: 1, generated: 0, plugins: vec![] }), R).unwrap();
        LIVE.with(|l| *l.borrow_mut() = Some(live_at(&dir, R, index)));
        let plugins_dir = install::folder(&dir);
        let placed = install::install(&StdFs, &plugins_dir, &package::read(&package(&manifest())).unwrap(), "1").unwrap();
        rescan();
        with_live(|l| l.record.store_allowed = false);
        // The mark cannot be read (a folder in its place): nothing set, try again later.
        std::fs::remove_file(placed.target.join(install::MARK)).unwrap();
        std::fs::create_dir_all(placed.target.join(install::MARK)).unwrap();
        let now = act(PluginsAct::Keywords("echo".into(), Some(vec!["mine".into()])));
        assert_eq!(now.line, text::KEYWORDS_LATER);
        assert!(with_live(|l| l.record.plugins.is_empty()).unwrap());
        std::fs::remove_dir(placed.target.join(install::MARK)).unwrap();
        std::fs::write(placed.target.join(install::MARK), "1").unwrap();
        let now = act(PluginsAct::Keywords("echo".into(), Some(vec!["mine".into()])));
        assert_eq!((now.line.as_str(), now.installed[0].keywords.clone()), ("", vec!["mine".to_string()]));
        let stored = record::decode(&std::fs::read_to_string(dir.join(record::FILE)).unwrap()).unwrap();
        assert_eq!(stored.plugins.get("echo").and_then(|s| s.install.as_deref()), Some("1"), "bound to the folder's mark");
        // 停用 written, then the list cannot be read again (a folder in its place): the page shows what was written.
        let list = plugins_dir.join(install::DISABLED);
        let now = act(PluginsAct::Enable("echo".into(), false));
        assert_eq!(now.installed[0].enabled, Some(false));
        std::fs::remove_file(&list).unwrap();
        std::fs::create_dir_all(&list).unwrap();
        rescan();
        assert_eq!(current().unwrap().installed[0].enabled, Some(false));
        LIVE.with(|l| *l.borrow_mut() = None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The real disk, except that `plugins/disabled.txt` cannot be read once it has been written over.
    struct ListUnreadableAfterWrite(std::cell::Cell<bool>);

    impl Fs for ListUnreadableAfterWrite {
        fn exists(&self, p: &Path) -> std::io::Result<bool> {
            StdFs.exists(p)
        }
        fn create_dir_all(&self, p: &Path) -> std::io::Result<()> {
            StdFs.create_dir_all(p)
        }
        fn write(&self, p: &Path, data: &[u8]) -> std::io::Result<()> {
            StdFs.write(p, data)
        }
        fn rename(&self, from: &Path, to: &Path) -> std::io::Result<()> {
            StdFs.rename(from, to)
        }
        fn replace(&self, from: &Path, to: &Path) -> std::io::Result<()> {
            let r = StdFs.replace(from, to);
            if r.is_ok() && to.file_name().is_some_and(|n| n == install::DISABLED) {
                self.0.set(true);
            }
            r
        }
        fn remove_dir_all(&self, p: &Path) -> std::io::Result<()> {
            StdFs.remove_dir_all(p)
        }
        fn read(&self, p: &Path, max: usize) -> std::io::Result<Vec<u8>> {
            if self.0.get() && p.file_name().is_some_and(|n| n == install::DISABLED) {
                return Err(std::io::Error::other("refused"));
            }
            StdFs.read(p, max)
        }
        fn dir_names(&self, p: &Path) -> std::io::Result<Vec<String>> {
            StdFs.dir_names(p)
        }
    }

    /// The suggestion of round 5: 停用 written, and the very first read of the list after it fails. The page shows
    /// the plug-in off, from the list as written, not on from the list read before.
    #[test]
    fn a_list_written_shows_even_when_the_first_read_after_it_fails() {
        let dir = std::env::temp_dir().join(format!("ft-plugins-first-reread-{}", std::process::id()));
        let index = index::decode(&index::encode(&index::File { v: 1, generated: 0, plugins: vec![] }), R).unwrap();
        LIVE.with(|l| *l.borrow_mut() = Some(live_at(&dir, R, index)));
        install::install(&StdFs, &install::folder(&dir), &package::read(&package(&manifest())).unwrap(), "1").unwrap();
        rescan();
        assert_eq!(current().unwrap().installed[0].enabled, Some(true));
        let fs = ListUnreadableAfterWrite(std::cell::Cell::new(false));
        set_enabled(&fs, "echo", false);
        assert!(fs.0.get() && fs.read(&install::folder(&dir).join(install::DISABLED), usize::MAX).is_err(), "written, and the reread refused");
        assert_eq!(current().unwrap().installed[0].enabled, Some(false), "off, as written");
        assert_eq!(std::fs::read_to_string(install::folder(&dir).join(install::DISABLED)).unwrap(), "echo\n");
        LIVE.with(|l| *l.borrow_mut() = None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 安装 for an id the list in hand does not have says so; it never comes to nothing.
    #[test]
    fn an_install_of_what_the_list_does_not_have_says_so() {
        let dir = std::env::temp_dir().join(format!("ft-plugins-unlisted-{}", std::process::id()));
        let index = index::decode(&index::encode(&index::File { v: 1, generated: 0, plugins: vec![] }), R).unwrap();
        LIVE.with(|l| *l.borrow_mut() = Some(live_at(&dir, R, index)));
        with_live(|l| l.record.store_allowed = true);
        assert_eq!(act(PluginsAct::Install { id: "echo".into(), version: Version::parse("0.1.0").unwrap() }).line, text::NOT_LISTED);
        with_live(|l| l.index = None);
        assert_eq!(act(PluginsAct::Install { id: "echo".into(), version: Version::parse("0.1.0").unwrap() }).line, text::NOT_LISTED);
        LIVE.with(|l| *l.borrow_mut() = None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_package_is_taken_only_whole_hashed_and_matching_its_entry() {
        let m = manifest();
        let bytes = package(&m);
        let e = entry_of(&m, &bytes);
        let text = index::encode(&index::File { v: 1, generated: 0, plugins: vec![e.clone()] });
        let entry = index::decode(&text, R).unwrap().plugins.remove(0);
        let mut files = HashMap::new();
        files.insert(e.package.url.clone(), (200, bytes.clone()));
        let p = fetch_package(&server(files.clone()), &entry).unwrap();
        assert_eq!(p.plugin.id, "echo");
        // A byte changed: the hash fails.
        let mut changed = files.clone();
        changed.get_mut(&e.package.url).unwrap().1[10] ^= 1;
        assert_eq!(fetch_package(&server(changed), &entry), Err(text::HASH_FAILED.to_string()));
        // A longer body is refused by the limit, a shorter one by the size.
        let mut longer = files.clone();
        longer.get_mut(&e.package.url).unwrap().1.push(0);
        assert_eq!(fetch_package(&server(longer), &entry), Err(text::HASH_FAILED.to_string()));
        let mut shorter = files.clone();
        shorter.get_mut(&e.package.url).unwrap().1.pop();
        assert_eq!(fetch_package(&server(shorter), &entry), Err(text::HASH_FAILED.to_string()));
        // Gone, or the network down.
        assert!(fetch_package(&server(HashMap::new()), &entry).unwrap_err().contains("404"));
        let down = |_: &str, _: usize| Err(FetchError::Send("no network".into()));
        assert_eq!(fetch_package(&down, &entry), Err(text::DOWNLOAD_FAILED.to_string()));
        // The right hash of a package whose manifest differs from the entry: refused by field.
        let other = Manifest { name: "Echo 2".into(), ..manifest() };
        let other_bytes = package(&other);
        let mut e2 = entry_of(&other, &other_bytes);
        e2.name = "Echo".into();
        let text = index::encode(&index::File { v: 1, generated: 0, plugins: vec![e2.clone()] });
        let entry2 = index::decode(&text, R).unwrap().plugins.remove(0);
        let mut files2 = HashMap::new();
        files2.insert(e2.package.url.clone(), (200, other_bytes));
        assert!(fetch_package(&server(files2), &entry2).unwrap_err().contains("name"));
    }
}
