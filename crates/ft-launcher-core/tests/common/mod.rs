//! Shared by the vector tests: the spec's tables parsed from the spec itself, and a harness that drives a
//! session the way the Windows crate does.
#![allow(dead_code)]

use std::sync::Arc;

use ft_launcher_core::catalog::{CatalogBuilder, CatalogSnapshot, RawItem, RawTarget, ScanOutcome, SourceId, SOURCES};
use ft_launcher_core::persist::{decode_settings, decode_user_data, encode_settings, encode_user_data};
use ft_launcher_core::placement::{Dpi, MonitorInfo, PlaceInput, RectPx};
use ft_launcher_core::matcher::Matcher;
use ft_launcher_core::name::IndexedName;
use ft_launcher_core::session::{Effect, Event, Key, LaunchOutcome, LaunchRequest, Line, MenuItem, Row, Section, Session, Status};
use ft_launcher_core::text::Query;
use ft_launcher_core::settings::Settings;
use ft_launcher_core::user::UserData;

pub const SPEC: &str = include_str!("../../../../specs/01-launcher.md");

/// The text of one section, from its heading line to the next heading of level 2 or 3.
pub fn section(heading_start: &str) -> &'static str {
    let start = SPEC.find(heading_start).unwrap_or_else(|| panic!("spec has no heading {heading_start}"));
    let body = &SPEC[start + heading_start.len()..];
    let end = body.find("\n### ").into_iter().chain(body.find("\n## ")).min().unwrap_or(body.len());
    &body[..end]
}

/// The first fenced JSON block of a section.
fn json_block(section_text: &str) -> &str {
    let open = section_text.find("```json").expect("section has a JSON block");
    let rest = &section_text[open + "```json".len()..];
    let close = rest.find("```").expect("JSON block is closed");
    &rest[..close]
}

#[derive(Clone, Debug, serde::Deserialize)]
pub struct CatRow {
    pub id: String,
    pub name: String,
    pub target: String,
}

/// The 4.1 catalog. Fails when the parse finds fewer rows than the block has.
pub fn cat_a() -> Vec<CatRow> {
    let block = json_block(section("### 4.1 "));
    let rows: Vec<CatRow> = serde_json::from_str(block).expect("CAT-A parses");
    let raw = block.lines().filter(|l| l.contains("\"id\":")).count();
    assert_eq!(rows.len(), raw, "CAT-A rows parsed vs rows in the spec");
    assert!(!rows.is_empty());
    rows
}

fn cells(line: &str) -> Vec<&str> {
    let t = line.trim();
    let t = t.strip_prefix('|').and_then(|t| t.strip_suffix('|')).unwrap_or_else(|| panic!("not a table row: {line}"));
    t.split('|').map(str::trim).collect()
}

/// The content of a code span, or the whole cell when it has none.
fn code(cell: &str) -> String {
    match (cell.find('`'), cell.rfind('`')) {
        (Some(a), Some(b)) if b > a => cell[a + 1..b].to_string(),
        _ => cell.to_string(),
    }
}

/// Catalog ids in a cell: "A01", "A03, A04", or "A01 ～ A14 全部".
fn ids(cell: &str) -> Vec<String> {
    let found: Vec<u32> = cell
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter_map(|w| w.strip_prefix('A').and_then(|n| n.parse().ok()))
        .collect();
    if cell.contains('～') {
        assert_eq!(found.len(), 2, "range cell {cell}");
        (found[0]..=found[1]).map(|n| format!("A{n:02}")).collect()
    } else {
        found.into_iter().map(|n| format!("A{n:02}")).collect()
    }
}

fn table_rows(section_text: &'static str, prefix: &str) -> Vec<Vec<&'static str>> {
    let rows: Vec<Vec<&str>> = section_text.lines().filter(|l| l.trim_start().starts_with(prefix)).map(cells).collect();
    let raw = section_text.matches(prefix).count();
    assert_eq!(rows.len(), raw, "rows starting with {prefix} parsed vs occurrences in the section");
    rows
}

#[derive(Clone, Debug)]
pub struct MRow {
    pub id: String,
    pub query: String,
    pub must: Vec<String>,
    pub must_not: Vec<String>,
    pub first: Option<String>,
}

/// The 4.3 match table. Every row must parse; the count must equal the rows in the section.
pub fn m_rows() -> Vec<MRow> {
    let rows: Vec<MRow> = table_rows(section("### 4.3 "), "| M-")
        .into_iter()
        .map(|c| {
            assert_eq!(c.len(), 6, "M row has six cells: {c:?}");
            let query = if c[1].contains('`') { code(c[1]) } else { String::new() };
            let first = ids(c[4]);
            MRow { id: c[0].to_string(), query, must: ids(c[2]), must_not: ids(c[3]), first: first.first().cloned() }
        })
        .collect();
    assert!(rows.len() >= 27, "4.3 has at least M-01 to M-27");
    rows
}

pub fn m_row(id: &str) -> MRow {
    m_rows().into_iter().find(|r| r.id == id).unwrap_or_else(|| panic!("{id} is not in the spec"))
}

#[derive(Clone, Debug)]
pub enum Marked {
    Whole,
    /// Pieces to find left to right, case-sensitive, in the displayed name.
    Pieces(Vec<String>),
}

#[derive(Clone, Debug)]
pub struct HRow {
    pub id: String,
    pub query: String,
    pub name: String,
    pub marked: Marked,
}

/// The 4.3 highlight table.
pub fn h_rows() -> Vec<HRow> {
    let rows: Vec<HRow> = table_rows(section("### 4.3 "), "| H-")
        .into_iter()
        .map(|c| {
            assert_eq!(c.len(), 4, "H row has four cells: {c:?}");
            let marked = if c[3].contains("整个名称") {
                Marked::Whole
            } else {
                // Drop the explanation in full-width parentheses, then take code spans and 「」 quotes in order.
                let mut text = c[3].to_string();
                while let (Some(a), Some(b)) = (text.find('（'), text.find('）')) {
                    text.replace_range(a..b + '）'.len_utf8(), "");
                }
                let pieces = quoted(&text);
                assert!(!pieces.is_empty(), "H row names marked characters: {c:?}");
                Marked::Pieces(pieces)
            };
            HRow { id: c[0].to_string(), query: code(c[1]), name: c[2].to_string(), marked }
        })
        .collect();
    assert!(rows.len() >= 6, "4.3 has at least H-01 to H-06");
    rows
}

pub fn h_row(id: &str) -> HRow {
    h_rows().into_iter().find(|r| r.id == id).unwrap_or_else(|| panic!("{id} is not in the spec"))
}

/// The code spans and 「」 quotes of `text`, in order.
fn quoted(text: &str) -> Vec<String> {
    let mut pieces = Vec::new();
    let mut rest = text;
    loop {
        let next = [rest.find('`').map(|i| (i, '`', '`')), rest.find('「').map(|i| (i, '「', '」'))].into_iter().flatten().min_by_key(|t| t.0);
        let Some((i, open, close)) = next else { break };
        let after = &rest[i + open.len_utf8()..];
        let end = after.find(close).expect("quote is closed");
        pieces.push(after[..end].to_string());
        rest = &after[end + close.len_utf8()..];
    }
    pieces
}

/// Character indices of the marked pieces in `name`.
pub fn marked_indices(name: &str, marked: &Marked) -> Vec<u32> {
    let chars: Vec<char> = name.chars().collect();
    match marked {
        Marked::Whole => (0..chars.len() as u32).collect(),
        Marked::Pieces(pieces) => {
            let mut out = Vec::new();
            let mut from = 0usize;
            for p in pieces {
                let pc: Vec<char> = p.chars().collect();
                let at = (from..=chars.len() - pc.len())
                    .find(|&i| chars[i..i + pc.len()] == pc[..])
                    .unwrap_or_else(|| panic!("{p} not in {name} after {from}"));
                out.extend((at..at + pc.len()).map(|i| i as u32));
                from = at + pc.len();
            }
            out
        }
    }
}

#[derive(Clone, Debug, serde::Deserialize)]
pub struct LayoutMonitor {
    pub id: String,
    pub primary: bool,
    pub origin: [i32; 2],
    pub size: [i32; 2],
    pub scale: f64,
    pub taskbar: String,
}

#[derive(Clone, Debug, serde::Deserialize)]
struct Layout {
    monitors: Vec<LayoutMonitor>,
}

#[derive(Clone, Debug, serde::Deserialize)]
struct CatName {
    id: String,
    name: String,
}

/// The 4.12 catalog CAT-C. It gives names only; every target is an executable file that exists, so each row
/// gets one of its own. Fails when the parse finds fewer rows than the block has.
pub fn cat_c() -> Vec<CatRow> {
    let block = json_block(section("### 4.12 "));
    let rows: Vec<CatName> = serde_json::from_str(block).expect("CAT-C parses");
    let raw = block.lines().filter(|l| l.contains("\"id\":")).count();
    assert_eq!(rows.len(), raw, "CAT-C rows parsed vs rows in the spec");
    assert!(!rows.is_empty());
    rows.into_iter().map(|r| CatRow { target: format!(r"C:\Apps\{}\{}.exe", r.id, r.id), id: r.id, name: r.name }).collect()
}

/// The 4.14 catalog CAT-E, names only like CAT-C. Its names hold the Kelvin sign and the long s written as
/// JSON escapes, which the JSON parse turns into those characters.
pub fn cat_e() -> Vec<CatRow> {
    let block = json_block(section("### 4.14 "));
    let rows: Vec<CatName> = serde_json::from_str(block).expect("CAT-E parses");
    let raw = block.lines().filter(|l| l.contains("\"id\":")).count();
    assert_eq!(rows.len(), raw, "CAT-E rows parsed vs rows in the spec");
    assert!(!rows.is_empty());
    rows.into_iter().map(|r| CatRow { target: format!(r"C:\Apps\{}\{}.exe", r.id, r.id), id: r.id, name: r.name }).collect()
}

/// Catalog ids of CAT-A, CAT-C or CAT-E in a cell, in order: "C06, C12", "C13 在 C14 之前", "A02, A10".
fn cat_ids(cell: &str) -> Vec<String> {
    cell.split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| w.len() > 1 && (w.starts_with('A') || w.starts_with('C') || w.starts_with('E')) && w[1..].bytes().all(|b| b.is_ascii_digit()))
        .map(str::to_string)
        .collect()
}

#[derive(Clone, Debug)]
pub enum XExpect {
    /// The rows that must and must not be among the results.
    Members { must: Vec<String>, must_not: Vec<String> },
    /// `first` comes before `then`.
    Order { first: String, then: String },
}

#[derive(Clone, Debug)]
pub struct XRow {
    pub id: String,
    pub query: String,
    pub expect: XExpect,
}

impl XRow {
    /// The catalog the row runs on: CAT-A when it names CAT-A rows (X-31 to X-34), otherwise CAT-C.
    pub fn catalog(&self) -> Vec<CatRow> {
        let ids = match &self.expect {
            XExpect::Members { must, must_not } => must.iter().chain(must_not).cloned().collect::<Vec<_>>(),
            XExpect::Order { first, then } => vec![first.clone(), then.clone()],
        };
        assert!(!ids.is_empty(), "{}: names rows", self.id);
        if ids.iter().all(|i| i.starts_with('A')) {
            cat_a()
        } else {
            assert!(ids.iter().all(|i| i.starts_with('C')), "{}: one catalog", self.id);
            cat_c()
        }
    }
}

/// The 4.12 tables: membership rows have five cells, order rows four. Every row must parse; the count must
/// equal the rows in the section.
pub fn x_rows() -> Vec<XRow> {
    let rows: Vec<XRow> = table_rows(section("### 4.12 "), "| X-")
        .into_iter()
        .map(|c| {
            let query = code(c[1]);
            let expect = match c.len() {
                5 => XExpect::Members { must: cat_ids(c[2]), must_not: cat_ids(c[3]) },
                4 => {
                    let ids = cat_ids(c[2]);
                    assert!(ids.len() == 2 && c[2].contains("之前"), "order cell {:?}", c[2]);
                    XExpect::Order { first: ids[0].clone(), then: ids[1].clone() }
                }
                n => panic!("X row has {n} cells: {c:?}"),
            };
            XRow { id: c[0].to_string(), query, expect }
        })
        .collect();
    assert!(rows.len() >= 34, "4.12 has at least X-01 to X-34");
    rows
}

pub fn x_row(id: &str) -> XRow {
    x_rows().into_iter().find(|r| r.id == id).unwrap_or_else(|| panic!("{id} is not in the spec"))
}

#[derive(Clone, Debug)]
pub enum YExpect {
    /// The rows that must and must not be among the results.
    Members { must: Vec<String>, must_not: Vec<String> },
    /// `first` comes before `then`.
    Order { first: String, then: String },
    /// The result row of `row` marks the `marked` pieces and none of the `unmarked` ones.
    Marks { row: String, marked: Vec<String>, unmarked: Vec<String> },
}

#[derive(Clone, Debug)]
pub struct YRow {
    pub id: String,
    pub query: String,
    pub expect: YExpect,
}

/// The two 4.14 tables, on CAT-E: membership rows have five cells; order and highlight rows four. Every row
/// must parse; the count must equal the rows in the section.
pub fn y_rows() -> Vec<YRow> {
    let rows: Vec<YRow> = table_rows(section("### 4.14 "), "| Y-")
        .into_iter()
        .map(|c| {
            let query = code(c[1]);
            let expect = match c.len() {
                5 => YExpect::Members { must: cat_ids(c[2]), must_not: cat_ids(c[3]) },
                4 if c[2].contains("之前") => {
                    let ids = cat_ids(c[2]);
                    assert_eq!(ids.len(), 2, "order cell {:?}", c[2]);
                    YExpect::Order { first: ids[0].clone(), then: ids[1].clone() }
                }
                4 if c[2].contains("标出") => {
                    let ids = cat_ids(c[2]);
                    assert_eq!(ids.len(), 1, "highlight cell {:?}", c[2]);
                    let (yes, no) = c[2].split_once("不标出").unwrap_or((c[2], ""));
                    YExpect::Marks { row: ids[0].clone(), marked: quoted(yes), unmarked: quoted(no) }
                }
                n => panic!("Y row has {n} cells: {c:?}"),
            };
            YRow { id: c[0].to_string(), query, expect }
        })
        .collect();
    assert!(rows.len() >= 20, "4.14 has at least Y-01 to Y-20");
    rows
}

pub fn y_row(id: &str) -> YRow {
    y_rows().into_iter().find(|r| r.id == id).unwrap_or_else(|| panic!("{id} is not in the spec"))
}

/// LAYOUT-1 from 4.8.
pub fn layout_1() -> Vec<LayoutMonitor> {
    let l: Layout = serde_json::from_str(json_block(section("### 4.8 "))).expect("LAYOUT-1 parses");
    assert_eq!(l.monitors.len(), 3);
    l.monitors
}

/// Taskbar thickness used for the test layouts, in logical units.
pub const TASKBAR_DIP: i32 = 48;

pub fn monitor_info(m: &LayoutMonitor) -> MonitorInfo {
    let dpi = (m.scale * 96.0).round() as u32;
    let bounds = RectPx { left: m.origin[0], top: m.origin[1], right: m.origin[0] + m.size[0], bottom: m.origin[1] + m.size[1] };
    let bar = (TASKBAR_DIP as f64 * m.scale).round() as i32;
    let mut work = bounds;
    match m.taskbar.as_str() {
        "bottom" => work.bottom -= bar,
        "top" => work.top += bar,
        "left" => work.left += bar,
        "right" => work.right -= bar,
        "none" => {}
        other => panic!("taskbar {other}"),
    }
    MonitorInfo { primary: m.primary, bounds, work, dpi: Dpi(dpi) }
}

pub fn one_monitor() -> Vec<MonitorInfo> {
    let b = RectPx { left: 0, top: 0, right: 1920, bottom: 1080 };
    vec![MonitorInfo { primary: true, bounds: b, work: RectPx { bottom: 1032, ..b }, dpi: Dpi(96) }]
}

pub const AT_0: PlaceInput = PlaceInput { pointer_monitor: 0, foreground_monitor: 0 };

/// Items as the Start menu scan would report them for catalog rows.
pub fn raw_items(rows: &[CatRow]) -> Vec<RawItem> {
    rows.iter()
        .map(|r| match r.target.strip_prefix("packaged:") {
            Some(app) => RawItem {
                source: SourceId::PackagedApps,
                file: None,
                display_name: r.name.clone(),
                target: RawTarget::Packaged { app_id: app.to_string() },
            },
            None if r.target.contains("://") => RawItem {
                source: SourceId::DesktopUser,
                file: Some(format!(r"C:\Desktop\{}.url", r.name)),
                display_name: r.name.clone(),
                target: RawTarget::Url { url: r.target.clone(), scheme_has_handler: true },
            },
            None => RawItem {
                source: SourceId::StartMenuUser,
                file: Some(format!("C:\\Menu\\{}.lnk", r.name)),
                display_name: r.name.clone(),
                target: RawTarget::File { path: r.target.clone(), arguments: String::new(), working_dir: String::new() },
            },
        })
        .collect()
}

/// Every source scanned; the items go to the source each one names.
pub fn snapshot(items: Vec<RawItem>) -> Arc<CatalogSnapshot> {
    let mut b = CatalogBuilder::new();
    for s in SOURCES {
        b.apply(s, ScanOutcome::Ok(items.iter().filter(|i| i.source == s).cloned().collect()));
    }
    Arc::new(b.build())
}

pub struct Harness {
    pub s: Session,
    pub now: u64,
    pub rows: Vec<CatRow>,
    pub catalog: Arc<CatalogSnapshot>,
    pub at: PlaceInput,
}

impl Harness {
    pub fn cat_a() -> Harness {
        Harness::with_rows(cat_a())
    }

    pub fn with_rows(rows: Vec<CatRow>) -> Harness {
        let catalog = snapshot(raw_items(&rows));
        Harness::new(rows, catalog, Settings::default(), UserData::default(), one_monitor())
    }

    pub fn new(rows: Vec<CatRow>, catalog: Arc<CatalogSnapshot>, settings: Settings, user: UserData, monitors: Vec<MonitorInfo>) -> Harness {
        let mut s = Session::new(settings, user, monitors);
        s.handle(0, Event::CatalogReady(catalog.clone()));
        Harness { s, now: 1, rows, catalog, at: AT_0 }
    }

    /// Saves both stores, reads them back and starts a new session on the same catalog: a restart.
    pub fn restart(&self) -> Harness {
        let settings = decode_settings(&encode_settings(self.s.settings())).expect("settings round trip");
        let user = decode_user_data(&encode_user_data(self.s.user())).expect("user data round trip");
        let mut h = Harness::new(self.rows.clone(), self.catalog.clone(), settings, user, one_monitor());
        h.now = self.now + 1;
        h
    }

    pub fn ev(&mut self, e: Event) -> Vec<Effect> {
        self.now += 1;
        self.s.handle(self.now, e)
    }

    pub fn advance(&mut self, ms: u64) {
        self.now += ms;
    }

    pub fn summon(&mut self) -> Vec<Effect> {
        let at = self.at;
        self.ev(Event::Hotkey { focused: self.s.visible(), at })
    }

    pub fn ensure_visible(&mut self) {
        if !self.s.visible() {
            self.summon();
        }
    }

    pub fn key(&mut self, key: Key) -> Vec<Effect> {
        self.ev(Event::Key { key, composing: false })
    }

    /// Types `q` into an emptied input one character at a time, the way a user does. After every character
    /// the view is the empty view or results for exactly that text; never rows of an earlier text.
    pub fn type_text(&mut self, q: &str) -> Vec<Effect> {
        self.ensure_visible();
        let mut fx = self.ev(Event::TextChanged(String::new()));
        let mut typed = String::new();
        for c in q.chars() {
            typed.push(c);
            fx = self.ev(Event::TextChanged(typed.clone()));
            self.check_view_for(&typed);
        }
        fx
    }

    /// The view belongs to `text`.
    pub fn check_view_for(&self, text: &str) {
        let v = self.s.view();
        assert_eq!(self.s.text(), text);
        let Some(q) = Query::parse(text) else {
            assert!(v.rows.iter().all(|r| r.section != Section::Results), "{text:?}: results for an empty input");
            return;
        };
        let mut m = Matcher::new();
        for r in &v.rows {
            assert_eq!(r.section, Section::Results, "{text:?}");
            assert!(r.alias.is_none() || r.matched.is_none());
            let name = match (&r.alias, &r.matched) {
                (Some(a), _) => IndexedName::new(a),
                (_, Some(s)) => r.entry.synonyms.iter().find(|n| n.display == *s).expect("known system synonym").clone(),
                _ => r.entry.name.clone(),
            };
            let hit = m.match_name(&q, &name).unwrap_or_else(|| panic!("{text:?}: row {} is not a match", r.entry.name.display));
            assert_eq!(r.highlights, hit.highlights);
            assert!(r.highlights.iter().all(|&i| i < name.char_count));
        }
        assert_eq!(v.selected, if v.rows.is_empty() { None } else { Some(0) }, "{text:?}");
        if v.rows.is_empty() {
            assert!(matches!(v.lines[..], [Line::Status(Status::NoMatch { .. })]), "{text:?}: {:?}", v.lines);
        }
    }

    /// The catalog id of a row, or its display name when it is not a catalog row.
    pub fn label(&self, row: &Row) -> String {
        let name = &*row.entry.name.display;
        self.rows.iter().find(|r| r.name == name).map_or_else(|| name.to_string(), |r| r.id.clone())
    }

    pub fn labels(&self, section: Section) -> Vec<String> {
        self.s.view().rows.iter().filter(|r| r.section == section).map(|r| self.label(r)).collect()
    }

    pub fn search(&mut self, q: &str) -> Vec<String> {
        self.type_text(q);
        self.labels(Section::Results)
    }

    pub fn status(&self) -> Option<Status> {
        self.s.view().lines.iter().find_map(|l| match l {
            Line::Status(s) => Some(*s),
            _ => None,
        })
    }

    pub fn row_of(&self, label: &str) -> usize {
        self.s.view().rows.iter().position(|r| self.label(r) == label).unwrap_or_else(|| panic!("{label} is not shown"))
    }

    /// The pinned and recent areas after summoning and clearing the input.
    pub fn empty_view(&mut self) -> (Vec<String>, Vec<String>) {
        self.ensure_visible();
        self.ev(Event::TextChanged(String::new()));
        (self.labels(Section::Pinned), self.labels(Section::Recent))
    }

    /// Clicks a shown row and returns the launch ticket and request.
    pub fn click(&mut self, label: &str) -> (u64, LaunchRequest) {
        let row = self.row_of(label);
        launch_of(&self.ev(Event::RowClicked(row)))
    }

    pub fn menu(&mut self, label: &str) -> Vec<MenuItem> {
        let row = self.row_of(label);
        let fx = self.ev(Event::RowMenu(row));
        fx.into_iter()
            .find_map(|e| match e {
                Effect::ShowMenu { items, .. } => Some(items),
                _ => None,
            })
            .expect("a menu is shown")
    }

    /// Moves the selection to a shown row with the arrow keys and presses Enter.
    pub fn enter_on(&mut self, label: &str) -> Vec<Effect> {
        let row = self.row_of(label);
        while self.s.view().selected != Some(row) {
            self.key(Key::Down);
        }
        self.key(Key::Enter)
    }

    /// The catalog entry of a CAT-A id.
    pub fn entry(&self, label: &str) -> Arc<ft_launcher_core::catalog::Entry> {
        self.catalog.get(&self.key_of(label)).expect("entry in catalog").clone()
    }

    /// Opens the item menu of a shown row and chooses `item` from it.
    pub fn choose(&mut self, label: &str, item: MenuItem) -> Vec<Effect> {
        let key = self.s.view().rows[self.row_of(label)].entry.key.clone();
        self.menu(label);
        self.ev(Event::MenuChosen { key, item })
    }

    pub fn finish(&mut self, ticket: u64, outcome: LaunchOutcome) -> Vec<Effect> {
        self.ev(Event::LaunchFinished { ticket, outcome })
    }

    /// Searches `q`, clicks `label` and reports `outcome` for the launch.
    pub fn open_with(&mut self, q: &str, label: &str, outcome: LaunchOutcome) -> Vec<Effect> {
        self.type_text(q);
        let (ticket, _) = self.click(label);
        self.finish(ticket, outcome)
    }

    pub fn open(&mut self, q: &str, label: &str) {
        self.open_with(q, label, LaunchOutcome::Started);
    }

    pub fn set(&mut self, f: impl FnOnce(&mut Settings)) -> Vec<Effect> {
        let mut s = self.s.settings().clone();
        f(&mut s);
        self.ev(Event::SettingsChanged(s))
    }

    pub fn key_of(&self, label: &str) -> ft_launcher_core::catalog::EntryKey {
        let name = self.rows.iter().find(|r| r.id == label).map_or(label, |r| r.name.as_str());
        self.catalog.entries.iter().find(|e| &*e.name.display == name).expect("entry in catalog").key.clone()
    }
}

pub fn launch_of(effects: &[Effect]) -> (u64, LaunchRequest) {
    effects
        .iter()
        .find_map(|e| match e {
            Effect::Launch { ticket, request } => Some((*ticket, request.clone())),
            _ => None,
        })
        .expect("a launch is requested")
}

pub fn pos(list: &[String], id: &str) -> usize {
    list.iter().position(|x| x == id).unwrap_or_else(|| panic!("{id} not in {list:?}"))
}
