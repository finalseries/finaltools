//! Which actions appear (REQ-301 to REQ-303, REQ-309, REQ-320, REQ-323, spec 2.8's switches).

use std::borrow::Cow;
use std::fmt;

use crate::content::{Context, Facts, FileRef, FrontWindow, ItemKind, Selected, Unread, WindowKind};
use crate::recognize::PathForm;
use crate::registry::{ContentKind, NamedRow, CONTENT, NAMED};
use crate::settings::{ActionSettings, TerminalSetting};
use crate::terminal::start_folder;

/// A content action ready to run, carrying what running it needs. Only [`offer`] builds one, so its data
/// always agrees with the rule that offered it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ContentAction {
    OpenUrl(OpenUrl),
    GoToPath(GoToPath),
    WebSearch(WebSearch),
    CopyPath(CopyPath),
    OpenInTerminal(OpenInTerminal),
}

/// REQ-317: an `http://` or `https://` address to open in the default browser.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenUrl {
    address: String,
}

impl OpenUrl {
    pub fn address(&self) -> &str {
        &self.address
    }
}

/// REQ-319: a text of one of the path forms; [`crate::recognize::expand_path`] gives the path to open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GoToPath {
    text: String,
    form: PathForm,
}

impl GoToPath {
    /// Trimmed.
    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn form(&self) -> PathForm {
        self.form
    }
}

/// REQ-323, REQ-324: one engine's search for the text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebSearch {
    engine: String,
    /// The template's [`crate::search::Template::lookup_name`].
    lookup: String,
    url: String,
    query: String,
}

impl WebSearch {
    /// The engine's name.
    pub fn engine(&self) -> &str {
        &self.engine
    }

    /// The address to open.
    pub fn url(&self) -> &str {
        &self.url
    }

    /// The text searched, trimmed: the typed text, or the attached text when there is one (REQ-309).
    pub fn query(&self) -> &str {
        &self.query
    }
}

/// REQ-331: the text to put on the clipboard. Its `Debug` never shows the text.
#[derive(Clone, PartialEq, Eq)]
pub struct CopyPath {
    text: Result<String, Unread>,
}

impl CopyPath {
    /// One path per line, joined by CRLF. An error when the front window gave no folder, which fails when run
    /// (REQ-307).
    pub fn text(&self) -> Result<&str, Unread> {
        self.text.as_deref().map_err(|u| *u)
    }
}

impl fmt::Debug for CopyPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "CopyPath({:?})", self.text.as_ref().map(|_| ()))
    }
}

/// Where a terminal starts: a folder, or an attached item whose kind is read only when it runs. Its `Debug`
/// never shows the path.
#[derive(Clone, PartialEq, Eq)]
pub enum StartAt {
    Folder(String),
    Item(String),
}

impl fmt::Debug for StartAt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StartAt::Folder(_) => write!(f, "Folder"),
            StartAt::Item(_) => write!(f, "Item"),
        }
    }
}

/// REQ-332: where the terminal starts, and the terminal setting it was offered with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenInTerminal {
    at: Result<StartAt, Unread>,
    terminal: TerminalSetting,
}

impl OpenInTerminal {
    /// An error as for [`CopyPath::text`].
    pub fn at(&self) -> Result<&StartAt, Unread> {
        self.at.as_ref().map_err(|u| *u)
    }

    pub fn terminal(&self) -> &TerminalSetting {
        &self.terminal
    }
}

impl ContentAction {
    pub fn kind(&self) -> ContentKind {
        match self {
            ContentAction::OpenUrl(_) => ContentKind::OpenUrl,
            ContentAction::GoToPath(_) => ContentKind::GoToPath,
            ContentAction::WebSearch(_) => ContentKind::WebSearch,
            ContentAction::CopyPath(_) => ContentKind::CopyPath,
            ContentAction::OpenInTerminal(_) => ContentKind::OpenInTerminal,
        }
    }

    /// The name shown in the result list; a web search shows as 用〈名称〉搜索 (REQ-323).
    pub fn display(&self) -> Cow<'static, str> {
        match self {
            ContentAction::WebSearch(s) => Cow::Owned(format!("用{}搜索", s.engine)),
            _ => Cow::Borrowed(self.kind().row().display),
        }
    }

    /// Every name it is found by (REQ-302, REQ-303), the display name first. A web search is found by 用〈名称〉搜索,
    /// its engine's name, its template's lookup name (so `bing` finds 用必应搜索) and the names of web search
    /// itself.
    pub fn names(&self) -> Vec<Cow<'_, str>> {
        let row_names = self.kind().row().names.iter().map(|n| Cow::Borrowed(*n));
        let ContentAction::WebSearch(search) = self else {
            return row_names.collect();
        };
        let mut names = vec![self.display(), Cow::Borrowed(search.engine.as_str())];
        if !search.lookup.is_empty() {
            names.push(Cow::Borrowed(search.lookup.as_str()));
        }
        names.extend(row_names);
        names
    }
}

/// The content actions to show, and where.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Offer {
    /// Empty input, nothing attached: the pinned and recent zones show, with these actions on the front file
    /// manager window beside them (REQ-303).
    Idle(Vec<ContentAction>),
    /// Empty input with content attached: only these show, and no pinned or recent zone (REQ-302).
    Attached(Vec<ContentAction>),
    /// Text in the input. `searched` join the entries and named actions in the name search (REQ-302, REQ-303);
    /// `after` follow the name matches in this order (REQ-301 sections 2 and 3).
    Query { searched: Vec<ContentAction>, after: Vec<ContentAction> },
}

pub fn offer(cx: &Context, settings: &ActionSettings) -> Offer {
    let facts = cx.facts();
    let list = |facts: Facts| content_actions(&facts, settings);
    match (cx.attachment(), cx.query()) {
        (Some(_), None) => Offer::Attached(list(facts)),
        (Some(_), Some(_)) => Offer::Query { searched: list(facts), after: Vec::new() },
        (None, None) => Offer::Idle(list(facts)),
        (None, Some(_)) => Offer::Query {
            searched: list(Facts { window: facts.window, ..Facts::default() }),
            after: list(Facts { text: facts.text, ..Facts::default() }),
        },
    }
}

/// The enabled named actions in table order, with their names for the name search.
pub fn named_actions(settings: &ActionSettings) -> impl Iterator<Item = &'static NamedRow> + '_ {
    NAMED.iter().filter(|row| settings.enabled(row.action))
}

/// The enabled content actions whose rules hold, in table order.
fn content_actions(facts: &Facts, settings: &ActionSettings) -> Vec<ContentAction> {
    let mut out = Vec::new();
    for row in &CONTENT {
        if !settings.enabled(row.kind) {
            continue;
        }
        let Some(selected) = row.rules.iter().find_map(|rule| rule.select(facts)) else {
            continue;
        };
        match (row.kind, selected) {
            (ContentKind::OpenUrl, Selected::Url(address)) => out.push(ContentAction::OpenUrl(OpenUrl { address })),
            (ContentKind::GoToPath, Selected::Path(form, text)) => {
                out.push(ContentAction::GoToPath(GoToPath { text: text.to_owned(), form }));
            }
            (ContentKind::WebSearch, Selected::Text(text)) => {
                out.extend(settings.engines.iter().filter(|e| e.enabled).filter_map(|e| {
                    Some(ContentAction::WebSearch(WebSearch {
                        engine: e.name().to_owned(),
                        lookup: e.template.lookup_name().to_owned(),
                        url: e.template.url_for(text)?,
                        query: text.to_owned(),
                    }))
                }));
            }
            (ContentKind::CopyPath, Selected::Files(files)) => {
                let paths: Vec<&str> = files.iter().map(|f| f.path.as_str()).collect();
                out.push(ContentAction::CopyPath(CopyPath { text: Ok(paths.join("\r\n")) }));
            }
            (ContentKind::CopyPath, Selected::Window(w)) => {
                out.push(ContentAction::CopyPath(CopyPath { text: window_folder(w) }));
            }
            (ContentKind::OpenInTerminal, Selected::Files([file])) => {
                let terminal = settings.terminal.clone();
                out.push(ContentAction::OpenInTerminal(OpenInTerminal { at: item_start(file), terminal }));
            }
            (ContentKind::OpenInTerminal, Selected::Window(w)) => {
                let (at, terminal) = (window_folder(w).map(StartAt::Folder), settings.terminal.clone());
                out.push(ContentAction::OpenInTerminal(OpenInTerminal { at, terminal }));
            }
            // A rule CONTENT does not give this kind.
            _ => {}
        }
    }
    out
}

/// Offered only for a file manager window (its rule), so `Other` does not reach it.
fn window_folder(w: &FrontWindow) -> Result<String, Unread> {
    match &w.kind {
        WindowKind::FileManager { folder } => folder.clone(),
        WindowKind::Other => Err(Unread::NoPath),
    }
}

/// A known kind gets its start folder now; an unknown one is read when it runs. A file whose path holds no
/// separator has no folder.
fn item_start(file: &FileRef) -> Result<StartAt, Unread> {
    match file.kind {
        ItemKind::Unknown => Ok(StartAt::Item(file.path.clone())),
        kind => start_folder(&file.path, kind == ItemKind::Folder).map(StartAt::Folder).ok_or(Unread::NoPath),
    }
}
