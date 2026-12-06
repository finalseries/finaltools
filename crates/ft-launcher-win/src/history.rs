//! The history mode of the window (02-clipboard, plan 1.6): what the app keeps while the history is shown, the
//! search and preview worker, and the scene the renderer draws. The window calls stay in `app`; nothing here
//! sends a message to one of our windows, so it may run while the app state is borrowed.
//!
//! The pure session (`ft_clip_core::session`) decides; this module feeds it the history from the engine and
//! turns its view into a [`HistoryScene`]. The worker (`clip-search`) lives only while the mode is shown: it
//! builds the fast index of plan 1.5 from the search names, answers search requests with their row texts, and
//! reads previews, a picture scaled to the pane before it reaches the renderer (S2).

use std::collections::HashMap;
use std::ops::Range;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{SystemTime, UNIX_EPOCH};

use ft_clip_core::content::PathKind;
use ft_clip_core::history::{Readouts, Refusal};
use ft_clip_core::model::{Entry, ItemId, Kind, Measure, SourceId, Time, Zone};
use ft_clip_core::search::{Caps, Cost, FastIndex, NameSource};
use ft_clip_core::search::names::RowText;
use ft_clip_core::search::{Filter, Item};
use ft_clip_core::session::layout::Layout;
use ft_clip_core::session::{Hit, ItemInfo, Request, Session, Status};
use ft_clip_win::engine::{Engine, Preview, RowSummary};
use ft_common::matcher::Matcher;
use ft_common::text::Query;
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;

use crate::render::{HistoryLine, HistoryScene, Marked, Picture, PreviewBody, PreviewScene, Renderer, PREVIEW_MARGIN};
use crate::theme::Palette;
use crate::util::{guarded, log};

/// Rows of a search answer that come with their row text (REQ-270); the rows after them show their summary.
pub const ROW_TEXTS: usize = 200;
/// A logical line of the text preview longer than this many UTF-16 units is laid out in pieces of it (S6).
pub const PIECE_UNITS: usize = 4_096;
/// Search names fetched from the engine per call while the index is built.
const NAMES_PER_CALL: usize = 128;
/// Lines of the preview handed to one paint at most, and characters.
const PAINT_PIECES: usize = 200;
const PAINT_CHARS: usize = 64 * 1024;
/// One step of the mouse wheel in the preview, in DIP.
pub const WHEEL_DIP: f32 = 54.0;

/// What a row shows of an item when the search gave no row text for it.
#[derive(Clone)]
pub enum Summary {
    Text(RowText),
    /// The thumbnail, ready for the renderer.
    Image(Picture),
    Files { name: RowText, first: PathKind, paths: usize },
    Unavailable,
}

/// The preview pane's content (REQ-263).
pub enum Doc {
    /// The text, or the path list, as lines: `pieces` are byte ranges of `body`; the view starts `offset` DIP into
    /// piece `first`.
    Lines { info: String, body: String, pieces: Vec<Range<usize>>, first: usize, offset: f32 },
    /// The picture scaled to the pane, in pixels.
    Picture { info: String, picture: Picture },
    Waiting { info: String },
    Unavailable { info: String, text: &'static str },
}

impl Doc {
    fn info(&self) -> &str {
        match self {
            Doc::Lines { info, .. } | Doc::Picture { info, .. } | Doc::Waiting { info } | Doc::Unavailable { info, .. } => info,
        }
    }
}

/// The history mode's part of the app.
pub struct HistoryMode {
    pub session: Session,
    pub engine: Option<Arc<Engine>>,
    /// The history as last read from the engine, by id.
    pub entries: HashMap<ItemId, Entry>,
    pub items: Vec<ItemInfo>,
    pub summaries: HashMap<ItemId, Summary>,
    pub sources: HashMap<SourceId, Option<String>>,
    /// The item the preview shows, and what it shows.
    pub preview: Option<(ItemId, Doc)>,
    pub worker: Option<Worker>,
    /// Workers of earlier summons, joined when the app ends.
    pub retired: Vec<JoinHandle<()>>,
    /// Test builds only: the next loss of activation does not hide the window (CW-12's scene).
    pub hold: bool,
    /// REQ-298's readouts as of the last read.
    pub readouts: Readouts,
}

impl HistoryMode {
    pub fn new(session: Session, engine: Option<Arc<Engine>>) -> HistoryMode {
        HistoryMode {
            session,
            engine,
            entries: HashMap::new(),
            items: Vec::new(),
            summaries: HashMap::new(),
            sources: HashMap::new(),
            preview: None,
            worker: None,
            retired: Vec::new(),
            hold: false,
            readouts: Readouts::default(),
        }
    }

    /// Reads the history from the engine; returns it as the session lists it.
    pub fn load(&mut self) -> Vec<ItemInfo> {
        let Some(engine) = &self.engine else { return Vec::new() };
        let snap = engine.snapshot();
        self.readouts = snap.readouts;
        self.entries = snap.pinned.iter().chain(&snap.normal).map(|e| (e.id(), e.clone())).collect();
        self.items = snap
            .pinned
            .iter()
            .chain(&snap.normal)
            .map(|e| ItemInfo { id: e.id(), kind: e.kind(), zone: e.zone() })
            .collect();
        if let Some(w) = &self.worker {
            w.send(Job::Items(self.kinds()));
        }
        self.items.clone()
    }

    fn kinds(&self) -> Vec<(ItemId, Kind)> {
        self.items.iter().map(|i| (i.id, i.kind)).collect()
    }

    /// Starts the worker for a summon.
    pub fn start_worker(&mut self, hwnd: isize, msg: u32) {
        self.stop_worker();
        let Some(engine) = self.engine.clone() else { return };
        match Worker::start(engine, self.kinds(), hwnd, msg) {
            Some(w) => self.worker = Some(w),
            None => log("history: the search worker could not be started"),
        }
    }

    /// At a hide: the worker goes, and with it the index; the rows' and the preview's content is dropped.
    pub fn release(&mut self) {
        self.stop_worker();
        self.summaries.clear();
        self.summaries.shrink_to_fit();
        self.preview = None;
        self.sources.clear();
        self.hold = false;
    }

    fn stop_worker(&mut self) {
        if let Some(w) = self.worker.take() {
            self.retired.retain(|t| !t.is_finished());
            self.retired.push(w.stop());
        }
    }

    /// Joins every worker; at the end of the program, before the engine stops.
    pub fn shutdown(&mut self) {
        self.stop_worker();
        for t in self.retired.drain(..) {
            let _ = t.join();
        }
    }

    pub fn send(&self, job: Job) {
        if let Some(w) = &self.worker {
            w.send(job);
        }
    }

    /// The answers the worker has posted.
    pub fn answers(&self) -> Vec<Answer> {
        self.worker.as_ref().map(|w| w.rx.try_iter().collect()).unwrap_or_default()
    }

    /// The summaries of these items, read from the engine when not known yet.
    pub fn ensure_summaries(&mut self, ids: &[ItemId]) {
        let missing: Vec<ItemId> = ids.iter().copied().filter(|id| !self.summaries.contains_key(id)).collect();
        if missing.is_empty() {
            return;
        }
        let Some(engine) = &self.engine else { return };
        for (id, s) in missing.iter().zip(engine.summaries(missing.clone())) {
            let s = match s {
                RowSummary::Text(t) => Summary::Text(t),
                RowSummary::Image(i) => Summary::Image(Picture::from_straight(i.width(), i.height(), i.pixels())),
                RowSummary::Files { name, first, paths } => Summary::Files { name, first, paths },
                RowSummary::Unavailable => Summary::Unavailable,
            };
            self.summaries.insert(*id, s);
        }
    }

    pub fn source_name(&mut self, id: SourceId) -> Option<String> {
        if id == SourceId::UNKNOWN {
            return None;
        }
        if let Some(n) = self.sources.get(&id) {
            return n.clone();
        }
        let n = self.engine.as_ref().and_then(|e| e.source_name(id));
        self.sources.insert(id, n.clone());
        n
    }

    /// The selected item when it is not the one the preview shows: the preview starts over for it. `pane` is the
    /// preview pane's size in pixels; `None` without a pane.
    pub fn preview_wanted(&mut self, pane: Option<(u32, u32)>) -> Option<(ItemId, (u32, u32))> {
        let selected = self.session.view().selected_id();
        let pane = pane?;
        match (selected, &self.preview) {
            (None, _) => {
                self.preview = None;
                None
            }
            (Some(id), Some((shown, _))) if *shown == id => None,
            (Some(id), _) => {
                let info = self.info(id);
                self.preview = Some((id, Doc::Waiting { info }));
                Some((id, pane))
            }
        }
    }

    /// Source, time of last use, and size (REQ-263).
    fn info(&mut self, id: ItemId) -> String {
        let Some(e) = self.entries.get(&id).cloned() else { return String::new() };
        let source = self.source_name(e.source()).unwrap_or_else(|| "未知来源".into());
        let size = match e.measure() {
            Measure::Text { .. } => String::new(),
            Measure::Image { width, height } => format!("{width} × {height}"),
            Measure::Files { files, folders, unknown } => format!("{} 个路径", files + folders + unknown),
        };
        let mut parts = vec![source, ago(now(), e.last_used())];
        if !size.is_empty() {
            parts.push(size);
        }
        parts.join("  ·  ")
    }

    /// The worker's preview of `id`: shown when it is still the item the preview wants. True when the preview
    /// found a text damaged: the engine has removed it, and the user is to be told (REQ-243), even when the list
    /// has already followed the removal and the preview wants another item.
    pub fn preview_read(&mut self, id: ItemId, preview: Preview) -> bool {
        let wanted = self.preview.as_ref().map(|(p, _)| *p) == Some(id);
        if matches!(preview, Preview::Damaged) {
            if wanted {
                self.preview = None;
            }
            self.summaries.remove(&id);
            return true;
        }
        if !wanted {
            return false;
        }
        let mut info = self.info(id);
        let kind = self.entries.get(&id).map(|e| e.kind());
        let doc = match preview {
            Preview::Text { text, chars } => {
                info.push_str(&format!("  ·  {chars} 个字符"));
                let pieces = pieces(&text);
                Doc::Lines { info, body: text, pieces, first: 0, offset: 0.0 }
            }
            Preview::Image { shown, .. } => Doc::Picture { info, picture: Picture::from_straight(shown.width(), shown.height(), shown.pixels()) },
            Preview::Files(paths) => {
                let mut body = String::new();
                let mut pieces = Vec::with_capacity(paths.len());
                for (p, exists) in paths {
                    let start = body.len();
                    body.push_str(&p.path);
                    body.push_str(match p.kind {
                        PathKind::File => "（文件）",
                        PathKind::Folder => "（文件夹）",
                        PathKind::Unknown => "",
                    });
                    if !exists {
                        body.push_str("（已失效）");
                    }
                    pieces.push(start..body.len());
                }
                Doc::Lines { info, body, pieces, first: 0, offset: 0.0 }
            }
            Preview::Unavailable => {
                // The row read again: an image found damaged here shows 图片不可用 in its row too (REQ-243).
                self.summaries.remove(&id);
                Doc::Unavailable { info, text: if kind == Some(Kind::Image) { "图片不可用" } else { "内容不可用" } }
            }
            // Handled above.
            Preview::Damaged => return true,
        };
        self.preview = Some((id, doc));
        false
    }

    /// A take of `id` was refused for `refusal`. A picture found unavailable by the take's check shows the
    /// placeholder in its row at once, as a preview that finds it does (REQ-243).
    pub fn take_refused(&mut self, id: ItemId, refusal: Refusal) {
        if refusal == Refusal::ImageUnavailable {
            self.summaries.remove(&id);
        }
    }

    /// Scrolls the text or path list of the preview by `delta` DIP (down when positive), never before the first
    /// line nor past the point where the last line ends at the bottom of the pane.
    pub fn scroll_preview(&mut self, renderer: &Renderer, width: f32, height: f32, delta: f32) -> bool {
        let Some((_, Doc::Lines { body, pieces, first, offset, .. })) = &mut self.preview else { return false };
        if pieces.is_empty() {
            return false;
        }
        let h = |k: usize| renderer.line_height(&body[pieces[k].clone()], width);
        let (before_first, before_offset) = (*first, *offset);
        *offset += delta;
        while *offset < 0.0 && *first > 0 {
            *first -= 1;
            *offset += h(*first);
        }
        if *offset < 0.0 {
            *offset = 0.0;
        }
        while *first + 1 < pieces.len() && *offset >= h(*first) {
            *offset -= h(*first);
            *first += 1;
        }
        // Not past the end: the lines from here on fill the pane, or the view backs up until they do.
        let mut below = -*offset;
        for k in *first..pieces.len() {
            below += h(k);
            if below >= height {
                break;
            }
        }
        if below < height {
            let mut short = height - below;
            while short > 0.0 && (*first > 0 || *offset > 0.0) {
                if *offset >= short {
                    *offset -= short;
                    short = 0.0;
                } else {
                    short -= *offset;
                    *offset = 0.0;
                    if *first > 0 {
                        *first -= 1;
                        *offset = h(*first);
                    }
                }
            }
        }
        (*first, *offset) != (before_first, before_offset)
    }

    /// What one paint of the history mode draws; `None` before the first summon.
    pub fn scene(&mut self, palette: Palette, dpi: u32) -> Option<HistoryScene> {
        let layout = self.session.layout()?;
        let d = |px: i32| px as f32 * 96.0 / dpi as f32;
        let r = |r: ft_common::placement::RectPx| D2D_RECT_F { left: d(r.left), top: d(r.top), right: d(r.right), bottom: d(r.bottom) };
        let view = self.session.view().clone();
        let on_screen: Vec<usize> = (view.top..view.rows.len()).take(layout.rows as usize).collect();
        let ids: Vec<ItemId> = on_screen.iter().map(|&k| view.rows[k].id).filter(|id| !self.summaries.contains_key(id)).collect();
        self.ensure_summaries(&ids);
        let now = now();
        let mut rows = Vec::with_capacity(on_screen.len());
        for &k in &on_screen {
            let row = &view.rows[k];
            let Some(entry) = self.entries.get(&row.id).cloned() else { continue };
            let source = self.source_name(entry.source()).unwrap_or_else(|| "未知来源".into());
            let (text, thumb) = row_text(row.text.as_ref(), self.summaries.get(&row.id), &entry, &layout, dpi);
            rows.push(HistoryLine {
                selected: view.selected == Some(k),
                kind: kind_mark(row.kind),
                text,
                thumb,
                detail: format!("{source}  ·  {}", ago(now, entry.last_used())),
                pinned: row.zone == Zone::Pinned,
                rule_above: row.zone == Zone::Normal && k > 0 && view.rows[k - 1].zone == Zone::Pinned,
            });
        }
        let empty = view.status.map(|s| status_text(s).to_string());
        let preview = layout.preview.map(|area| {
            let area = r(area);
            let (info, body) = match &self.preview {
                None => (String::new(), PreviewBody::Waiting),
                Some((_, doc)) => (doc.info().to_string(), paint_body(doc, dpi)),
            };
            PreviewScene { area, info, body }
        });
        let pinned = self.items.iter().filter(|i| i.zone == Zone::Pinned).count();
        let status = if pinned > 0 { format!("共 {} 条，置顶 {pinned} 条", self.items.len()) } else { format!("共 {} 条", self.items.len()) };
        let chips = Filter::ORDER.iter().zip(layout.chips).map(|(f, c)| (r(c), filter_label(*f), *f == view.filter)).collect();
        Some(HistoryScene {
            palette,
            dpi,
            input_bottom: d(layout.search_box.bottom),
            list: r(layout.list),
            row_height: d(layout.row(0).height()),
            chips,
            rows,
            empty,
            preview,
            status_top: d(layout.status.top),
            status,
        })
    }


    /// Test builds only: the history's lines of the state file the desktop tests read.
    #[cfg(feature = "desktop-tests")]
    pub fn test_lines(&mut self) -> String {
        let mut out = String::new();
        let Some(layout) = self.session.layout() else { return out };
        let dpi = layout.dpi.0;
        let view = self.session.view().clone();
        let filter = format!("{:?}", view.filter);
        out.push_str(&format!("htext\t{}\n", self.session.text()));
        out.push_str(&format!("hsearching\t{}\n", u8::from(self.session.searching())));
        out.push_str(&format!("hfilter\t{filter}\n"));
        out.push_str(&format!("hselected\t{}\n", view.selected.map_or("-".to_string(), |s| s.to_string())));
        out.push_str(&format!("htop\t{}\n", view.top));
        out.push_str(&format!("hstatus\t{}\n", view.status.map_or("-", status_text)));
        let r = self.readouts;
        out.push_str(&format!("hreadouts\t{}\t{}\t{}\t{}\t{}\n", r.total, r.text, r.image, r.files, r.pinned));
        if let Some(p) = self.session.placement() {
            out.push_str(&format!(
                "hplace\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
                p.monitor,
                p.x,
                p.y,
                p.width,
                p.max_height,
                layout.rows,
                u8::from(layout.preview.is_some())
            ));
        }
        let shown: Vec<ItemId> = view.rows.iter().take(64).map(|r| r.id).collect();
        self.ensure_summaries(&shown);
        for row in view.rows.iter().take(64) {
            let Some(entry) = self.entries.get(&row.id).cloned() else { continue };
            let (text, thumb) = row_text(row.text.as_ref(), self.summaries.get(&row.id), &entry, &layout, dpi);
            let marks: Vec<String> = text.marks.iter().map(|m| m.to_string()).collect();
            let source = self.source_name(entry.source()).unwrap_or_else(|| "未知来源".into());
            out.push_str(&format!(
                "hrow\t{}\t{:?}\t{}\t{}\t{}\t{}\n",
                kind_mark(row.kind),
                row.zone,
                text.text.replace(['\t', '\n', '\r'], " "),
                marks.join(","),
                u8::from(thumb.is_some()),
                source.replace('\t', " ")
            ));
        }
        match &self.preview {
            None => out.push_str("hpreview\t-\n"),
            Some((id, doc)) => {
                let what = match doc {
                    Doc::Lines { body, pieces, .. } => {
                        let lines: Vec<String> = pieces.iter().take(20).map(|r| body[r.clone()].replace('\t', " ")).collect();
                        format!("lines\t{}\t{}", pieces.len(), lines.join(" | "))
                    }
                    Doc::Picture { picture, .. } => format!("picture\t{}\t{}", picture.width, picture.height),
                    Doc::Waiting { .. } => "waiting".into(),
                    Doc::Unavailable { text, .. } => format!("unavailable\t{text}"),
                };
                out.push_str(&format!("hpreview\t{}\t{}\t{what}\n", id.0, doc.info()));
                if let Doc::Lines { body, pieces, first, .. } = doc {
                    // Where the view of a long preview is: its first piece, the number of pieces, and the last
                    // piece's length in code units (CG-01 scrolls to the end).
                    let last = pieces.last().map_or(0, |r| body[r.clone()].encode_utf16().count());
                    out.push_str(&format!("hscroll\t{first}\t{}\t{last}\n", pieces.len()));
                }
            }
        }
        out
    }

    /// The preview pane's text area in DIP: its width and height (for scrolling).
    pub fn preview_text_area(layout: &Layout, dpi: u32) -> Option<(f32, f32)> {
        let p = layout.preview?;
        let d = |px: i32| px as f32 * 96.0 / dpi as f32;
        Some((d(p.width()) - 2.0 * PREVIEW_MARGIN, d(p.height()) - crate::render::PREVIEW_INFO - PREVIEW_MARGIN))
    }
}

fn paint_body(doc: &Doc, dpi: u32) -> PreviewBody {
    match doc {
        Doc::Lines { body, pieces, first, offset, .. } => {
            let mut out = Vec::new();
            let mut chars = 0;
            for p in pieces.iter().skip(*first).take(PAINT_PIECES) {
                let s = &body[p.clone()];
                chars += s.len();
                out.push(s.to_string());
                if chars >= PAINT_CHARS {
                    break;
                }
            }
            PreviewBody::Lines { pieces: out, offset: *offset }
        }
        Doc::Picture { picture, .. } => {
            let s = 96.0 / dpi as f32;
            PreviewBody::Picture(picture.clone(), picture.width as f32 * s, picture.height as f32 * s)
        }
        Doc::Waiting { .. } => PreviewBody::Waiting,
        Doc::Unavailable { text, .. } => PreviewBody::Unavailable(text.to_string()),
    }
}

/// A row's text and thumbnail: the search's row text when it gave one (REQ-270), else the summary.
fn row_text(hit: Option<&RowText>, summary: Option<&Summary>, entry: &Entry, layout: &Layout, dpi: u32) -> (Marked, Option<(Picture, f32, f32)>) {
    if let Some(t) = hit {
        let suffix = match (summary, entry.measure()) {
            (_, Measure::Files { files, folders, unknown }) if files + folders + unknown > 1 => files_suffix(None, files, folders, unknown),
            (Some(Summary::Files { first, .. }), Measure::Files { .. }) => files_suffix(Some(*first), 0, 0, 0),
            _ => String::new(),
        };
        let mut m = marked(t);
        m.text.push_str(&suffix);
        return (m, None);
    }
    match (summary, entry.measure()) {
        (Some(Summary::Text(t)), _) => (marked(t), None),
        (Some(Summary::Image(p)), Measure::Image { width, height }) => {
            let (w, h) = layout.thumbnail_size(p.width, p.height);
            let s = 96.0 / dpi as f32;
            (Marked { text: format!("{width} × {height}"), marks: Vec::new() }, Some((p.clone(), w as f32 * s, h as f32 * s)))
        }
        (Some(Summary::Files { name, first, paths }), Measure::Files { files, folders, unknown }) => {
            let mut m = marked(name);
            let suffix = if *paths > 1 { files_suffix(None, files, folders, unknown) } else { files_suffix(Some(*first), 0, 0, 0) };
            m.text.push_str(&suffix);
            (m, None)
        }
        (Some(Summary::Unavailable), Measure::Image { .. }) => (Marked { text: "图片不可用".into(), marks: Vec::new() }, None),
        (Some(Summary::Unavailable), _) => (Marked { text: "内容不可用".into(), marks: Vec::new() }, None),
        _ => (Marked::default(), None),
    }
}

/// A row text as the renderer marks it: an ellipsis mark where the text is cut (REQ-260, REQ-270), the marked
/// characters as indices.
pub fn marked(t: &RowText) -> Marked {
    let lead = u32::from(t.cut_before);
    let mut text = String::with_capacity(t.text.len() + 6);
    if t.cut_before {
        text.push('…');
    }
    text.push_str(&t.text);
    if t.cut_after {
        text.push('…');
    }
    let marks = t.marks.iter().flat_map(|r| r.clone()).map(|i| i + lead).collect();
    Marked { text, marks }
}

/// What a file row says after the first path's name (REQ-262): one path, whether it is a file or a folder (an
/// unknown kind says nothing); several, how many files and folders, a count of 0 left out.
pub fn files_suffix(single: Option<PathKind>, files: u32, folders: u32, unknown: u32) -> String {
    match single {
        Some(PathKind::File) => "（文件）".into(),
        Some(PathKind::Folder) => "（文件夹）".into(),
        Some(PathKind::Unknown) => String::new(),
        None => {
            let mut parts = Vec::new();
            if files > 0 {
                parts.push(format!("{files} 个文件"));
            }
            if folders > 0 {
                parts.push(format!("{folders} 个文件夹"));
            }
            let n = files + folders + unknown;
            if parts.is_empty() {
                format!("  等 {n} 项")
            } else {
                format!("  等 {n} 项：{}", parts.join("，"))
            }
        }
    }
}

/// The time of last use as the row shows it (REQ-259; the format is the implementation's).
pub fn ago(now: Time, then: Time) -> String {
    let minutes = (now.0 - then.0).max(0) / 60_000;
    match minutes {
        0 => "刚刚".into(),
        1..=59 => format!("{minutes} 分钟前"),
        60..=1_439 => format!("{} 小时前", minutes / 60),
        _ => format!("{} 天前", minutes / 1_440),
    }
}

fn now() -> Time {
    Time(SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0))
}

/// The preview's lines: the text split at its line breaks (CR LF, CR, LF and REQ-260's other five), each line in
/// pieces of at most [`PIECE_UNITS`] UTF-16 units, never inside a character (S6). Byte ranges of `text`.
pub fn pieces(text: &str) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut units = 0;
    let mut chars = text.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        if matches!(c, '\r' | '\n' | '\u{0B}' | '\u{0C}' | '\u{85}' | '\u{2028}' | '\u{2029}') {
            out.push(start..i);
            let mut next = i + c.len_utf8();
            if c == '\r' && chars.peek().is_some_and(|(_, n)| *n == '\n') {
                chars.next();
                next += 1;
            }
            start = next;
            units = 0;
            continue;
        }
        if units + c.len_utf16() > PIECE_UNITS {
            out.push(start..i);
            start = i;
            units = 0;
        }
        units += c.len_utf16();
    }
    out.push(start..text.len());
    out
}

pub fn kind_mark(kind: Kind) -> &'static str {
    match kind {
        Kind::Text => "文本",
        Kind::Image => "图片",
        Kind::Files => "文件",
    }
}

pub fn filter_label(f: Filter) -> &'static str {
    match f {
        Filter::All => "全部",
        Filter::Text => "文本",
        Filter::Image => "图片",
        Filter::Files => "文件",
    }
}

/// What the list area says without a row (REQ-256, REQ-271).
pub fn status_text(s: Status) -> &'static str {
    match s {
        Status::Empty => "剪贴板历史为空",
        Status::NoMatch => "没有匹配的历史项",
    }
}

// ------------------------------------------------------------------------------------------------ worker

pub enum Job {
    /// The history changed: the index is built again before the next search.
    Items(Vec<(ItemId, Kind)>),
    Search(Request),
    Preview { id: ItemId, pane: (u32, u32) },
}

pub enum Answer {
    Found { generation: u64, hits: Vec<Hit> },
    Preview { id: ItemId, preview: Preview },
}

/// The `clip-search` thread of one summon.
pub struct Worker {
    tx: Sender<Job>,
    rx: Receiver<Answer>,
    thread: JoinHandle<()>,
}

impl Worker {
    fn start(engine: Arc<Engine>, items: Vec<(ItemId, Kind)>, hwnd: isize, msg: u32) -> Option<Worker> {
        let (tx, jobs) = mpsc::channel();
        let (out, rx) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("clip-search".into())
            .spawn(move || {
                let mut w = Work { engine, items, index: None, out, hwnd, msg };
                while let Ok(first) = jobs.recv() {
                    let mut batch = vec![first];
                    batch.extend(jobs.try_iter());
                    if guarded("history worker", || w.run(batch)).is_none() {
                        log("history worker: a job failed");
                    }
                }
            })
            .ok()?;
        Some(Worker { tx, rx, thread })
    }

    fn send(&self, job: Job) {
        let _ = self.tx.send(job);
    }

    /// Ends the thread after the job it is on; its handle, to join later.
    fn stop(self) -> JoinHandle<()> {
        drop(self.tx);
        self.thread
    }
}

struct Work {
    engine: Arc<Engine>,
    items: Vec<(ItemId, Kind)>,
    index: Option<FastIndex>,
    out: Sender<Answer>,
    hwnd: isize,
    msg: u32,
}

/// The worker reads a search name the index does not keep from the engine.
struct Names<'a>(&'a Engine);

impl NameSource for Names<'_> {
    fn read(&mut self, id: ItemId, name: usize, piece: &mut dyn FnMut(&str) -> bool) -> bool {
        match self.0.search_name(id, name) {
            Some(s) => {
                piece(&s);
                true
            }
            None => false,
        }
    }
}

impl Work {
    /// Of several jobs waiting, only the newest of each kind matters (REQ-272): the preview first, so moving
    /// the highlight is not held up by a search.
    fn run(&mut self, batch: Vec<Job>) {
        let (mut search, mut preview) = (None, None);
        for job in batch {
            match job {
                Job::Items(items) => {
                    self.items = items;
                    self.index = None;
                }
                Job::Search(r) => search = Some(r),
                Job::Preview { id, pane } => preview = Some((id, pane)),
            }
        }
        if let Some((id, pane)) = preview {
            let p = self.engine.preview(id, pane);
            self.answer(Answer::Preview { id, preview: p });
        }
        if let Some(r) = search {
            let hits = self.search(&r);
            self.answer(Answer::Found { generation: r.generation, hits });
        }
    }

    fn answer(&self, a: Answer) {
        if self.out.send(a).is_ok() {
            // SAFETY: posting to a window of this process; a window that is gone just loses the message.
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::PostMessageW(
                    Some(windows::Win32::Foundation::HWND(self.hwnd as *mut _)),
                    self.msg,
                    windows::Win32::Foundation::WPARAM(0),
                    windows::Win32::Foundation::LPARAM(0),
                );
            }
        }
    }

    /// The fast index of plan 1.5 over the history in zone order, built from the search names.
    fn build(&self) -> FastIndex {
        let mut all = Vec::with_capacity(self.items.len());
        for chunk in self.items.chunks(NAMES_PER_CALL) {
            let names = self.engine.search_names(chunk.iter().map(|(id, _)| *id).collect());
            for ((id, kind), names) in chunk.iter().zip(names) {
                all.push(Item { id: *id, kind: *kind, names });
            }
        }
        FastIndex::build(&all, Caps::PLAN)
    }

    fn search(&mut self, r: &Request) -> Vec<Hit> {
        let Some(q) = Query::parse(&r.query) else {
            return self.items.iter().filter(|(_, k)| r.filter.admits(*k)).map(|(id, _)| Hit { id: *id, text: None }).collect();
        };
        if self.index.is_none() {
            self.index = Some(self.build());
        }
        let Some(index) = &self.index else { return Vec::new() };
        let mut m = Matcher::new();
        let mut cost = Cost::default();
        let mut src = Names(&self.engine);
        let found = index.search(Some(&q), r.filter, &mut src, &mut m, &mut cost);
        found
            .into_iter()
            .enumerate()
            .map(|(k, f)| {
                let text = match f.name {
                    Some(n) if k < ROW_TEXTS => index.marks(&q, f.item, n, &mut src, &mut m).and_then(|marks| self.engine.hit_row(f.id, n, marks)),
                    _ => None,
                };
                Hit { id: f.id, text }
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn req_259_the_time_of_last_use_reads_as_how_long_ago() {
        let t = |m: i64| Time(m * 60_000);
        assert_eq!(ago(t(10), t(10)), "刚刚");
        assert_eq!(ago(t(10), t(9)), "1 分钟前");
        assert_eq!(ago(t(100), t(41)), "59 分钟前");
        assert_eq!(ago(t(100), t(40)), "1 小时前");
        assert_eq!(ago(t(3_000), t(1_561)), "23 小时前");
        assert_eq!(ago(t(3_000), t(1_560)), "1 天前");
        // A time ahead of the clock (the clock was set back) reads as now.
        assert_eq!(ago(t(1), t(5)), "刚刚");
    }

    #[test]
    fn req_262_a_file_row_says_what_its_paths_are() {
        assert_eq!(files_suffix(Some(PathKind::File), 0, 0, 0), "（文件）");
        assert_eq!(files_suffix(Some(PathKind::Folder), 0, 0, 0), "（文件夹）");
        assert_eq!(files_suffix(Some(PathKind::Unknown), 0, 0, 0), "");
        assert_eq!(files_suffix(None, 2, 1, 0), "  等 3 项：2 个文件，1 个文件夹");
        assert_eq!(files_suffix(None, 3, 0, 0), "  等 3 项：3 个文件");
        assert_eq!(files_suffix(None, 0, 2, 1), "  等 3 项：2 个文件夹");
        assert_eq!(files_suffix(None, 0, 0, 2), "  等 2 项");
    }

    #[test]
    fn req_260_req_270_a_cut_row_text_has_its_ellipsis_marks_and_the_marks_move_with_them() {
        let t = RowText { text: "abcdef".into(), marks: vec![1..3, 4..5], cut_before: true, cut_after: true };
        let m = marked(&t);
        assert_eq!(m.text, "…abcdef…");
        assert_eq!(m.marks, vec![2, 3, 5]);
        let t = RowText { text: "abc".into(), marks: vec![0..1, 2..3], cut_before: false, cut_after: false };
        assert_eq!(marked(&t), Marked { text: "abc".into(), marks: vec![0, 2] });
    }

    #[test]
    fn req_263_the_preview_keeps_every_line_break_and_cuts_long_lines_into_pieces() {
        let text = "a\r\nb\rc\nd\u{0B}e\u{0C}f\u{85}g\u{2028}h\u{2029}i\n";
        let lines: Vec<&str> = pieces(text).into_iter().map(|r| &text[r]).collect();
        assert_eq!(lines, vec!["a", "b", "c", "d", "e", "f", "g", "h", "i", ""]);
        // Indentation and tabs stay.
        let text = "  x\n\ty";
        let lines: Vec<&str> = pieces(text).into_iter().map(|r| &text[r]).collect();
        assert_eq!(lines, vec!["  x", "\ty"]);
        // A long line: pieces of 4,096 units, a pair never split.
        let long = format!("{}{}", "x".repeat(PIECE_UNITS - 1), "😀".repeat(3));
        let p: Vec<&str> = pieces(&long).into_iter().map(|r| &long[r]).collect();
        assert_eq!(p.len(), 2);
        assert_eq!(p[0].encode_utf16().count(), PIECE_UNITS - 1);
        assert_eq!(p[1], "😀😀😀");
        let all = "y".repeat(2 * PIECE_UNITS + 1);
        let n: Vec<usize> = pieces(&all).into_iter().map(|r| r.len()).collect();
        assert_eq!(n, vec![PIECE_UNITS, PIECE_UNITS, 1]);
    }

    struct Allow;
    impl ft_common::summon::SummonGate for Allow {
        fn allows_summon(&self) -> bool {
            true
        }
    }

    /// REQ-243, CI-10: a text the preview found damaged is told to the user even when the list has already
    /// followed its removal and the preview waits for another item; that item's preview is kept.
    #[test]
    fn req_243_a_damaged_text_is_told_even_after_the_list_moved_on() {
        let settings = ft_clip_core::session::Settings {
            take: ft_clip_core::settings::TakeMode::Paste,
            position: ft_common::summon::SummonPosition::PointerMonitor,
            hotkey: ft_common::summon::Hotkey::DEFAULT,
        };
        let mut h = HistoryMode::new(Session::new(settings, Vec::new(), None, Box::new(Allow)), None);
        let (damaged, next) = (ItemId(1), ItemId(2));
        h.preview = Some((next, Doc::Waiting { info: String::new() }));
        assert!(h.preview_read(damaged, Preview::Damaged), "the notice is due");
        assert!(matches!(h.preview, Some((id, Doc::Waiting { .. })) if id == next), "the other item's preview stays");
        // The answer for the item the preview wants clears it.
        assert!(h.preview_read(next, Preview::Damaged));
        assert!(h.preview.is_none());
        // A picture refused by a take shows the placeholder at once: its summary is read again (REQ-243).
        let row = || Summary::Text(RowText { text: "x".into(), marks: Vec::new(), cut_before: false, cut_after: false });
        h.summaries.insert(damaged, row());
        h.summaries.insert(next, row());
        h.take_refused(damaged, Refusal::ClipboardBusy);
        assert!(h.summaries.contains_key(&damaged), "another refusal keeps the row");
        h.take_refused(damaged, Refusal::ImageUnavailable);
        assert!(!h.summaries.contains_key(&damaged) && h.summaries.contains_key(&next));
        // Any other stale answer is dropped.
        h.preview = Some((next, Doc::Waiting { info: String::new() }));
        assert!(!h.preview_read(damaged, Preview::Unavailable));
        assert!(matches!(h.preview, Some((_, Doc::Waiting { .. }))));
    }
}
