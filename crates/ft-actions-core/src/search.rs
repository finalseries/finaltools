//! Web search (REQ-321 to REQ-324).

/// The longest text, in characters after trimming, that gets web search actions (REQ-323 asks for at least
/// 2,000). Encoded, 2,000 Han characters make an 18,000-byte query, well inside what browsers open.
pub const SEARCH_TEXT_LIMIT: usize = 2_000;

/// The query placeholder of a template.
pub const PLACEHOLDER: &str = "{q}";

/// An address template that starts with `http://` or `https://` (any case) and holds exactly one `{q}`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Template(String);

/// Why a template was refused (REQ-321).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TemplateError {
    /// It does not start with `http://` or `https://`.
    Scheme,
    NoPlaceholder,
    ManyPlaceholders,
}

impl Template {
    pub fn parse(text: &str) -> Result<Template, TemplateError> {
        let scheme_ok = ["http://", "https://"]
            .iter()
            .any(|s| text.get(..s.len()).is_some_and(|p| p.eq_ignore_ascii_case(s)));
        if !scheme_ok {
            return Err(TemplateError::Scheme);
        }
        match text.matches(PLACEHOLDER).count() {
            0 => Err(TemplateError::NoPlaceholder),
            1 => Ok(Template(text.to_owned())),
            _ => Err(TemplateError::ManyPlaceholders),
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// REQ-324: the address with the text, UTF-8 percent-encoded, in place of `{q}`. Every byte but the
    /// unreserved ones of RFC 3986 is encoded, so the text can change no part of the address but its own.
    pub fn url_for(&self, text: &str) -> String {
        self.0.replacen(PLACEHOLDER, &percent_encode(text), 1)
    }

    /// The host as written, such as `www.bing.com`; empty when the placeholder sits in it.
    pub fn host(&self) -> &str {
        let after_scheme = self.0.split_once("://").map_or("", |(_, rest)| rest);
        let host = after_scheme.split(['/', '?', '#', ':']).next().unwrap_or_default();
        if host.contains(PLACEHOLDER) {
            ""
        } else {
            host
        }
    }
}

fn percent_encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len() * 3);
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// One row of the engine list (REQ-321).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Engine {
    pub name: String,
    pub template: Template,
    pub enabled: bool,
}

/// Why an engine was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EngineError {
    /// The name is empty or only white space: nothing would show in 用〈名称〉搜索.
    EmptyName,
    Template(TemplateError),
}

impl Engine {
    pub fn new(name: &str, template: &str, enabled: bool) -> Result<Engine, EngineError> {
        if name.trim().is_empty() {
            return Err(EngineError::EmptyName);
        }
        let template = Template::parse(template).map_err(EngineError::Template)?;
        Ok(Engine { name: name.to_owned(), template, enabled })
    }
}

/// REQ-322: the list on first run, every engine enabled.
pub fn default_engines() -> Vec<Engine> {
    [
        ("必应", "https://www.bing.com/search?q={q}"),
        ("Google", "https://www.google.com/search?q={q}"),
        ("百度", "https://www.baidu.com/s?wd={q}"),
    ]
    .into_iter()
    .map(|(name, template)| Engine::new(name, template, true).expect("the default engines are valid"))
    .collect()
}
