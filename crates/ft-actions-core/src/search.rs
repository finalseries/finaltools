//! Web search (REQ-321 to REQ-324).

use crate::recognize::is_ipv4;

/// The longest text, in characters after trimming, that gets web search actions (REQ-323 asks for at least
/// 2,000). Encoded, 2,000 Han characters make an 18,000-byte query, well inside what browsers open.
pub const SEARCH_TEXT_LIMIT: usize = 2_000;

/// The query placeholder of a template.
pub const PLACEHOLDER: &str = "{q}";

/// An address template that starts with `http://` or `https://` (any case) and holds exactly one `{q}`, after
/// the host part.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Template {
    text: String,
    /// Where `{q}` starts.
    at: usize,
    /// `{q}` sits in the path, not the query or the fragment.
    in_path: bool,
}

/// Why a template was refused (REQ-321).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TemplateError {
    /// It does not start with `http://` or `https://`.
    Scheme,
    NoPlaceholder,
    ManyPlaceholders,
    /// `{q}` sits in the host part (user, host or port): the text would choose where the address goes
    /// (SAFE-302).
    PlaceholderInAuthority,
}

impl Template {
    pub fn parse(text: &str) -> Result<Template, TemplateError> {
        let scheme = ["http://", "https://"]
            .into_iter()
            .find(|s| text.get(..s.len()).is_some_and(|p| p.eq_ignore_ascii_case(s)))
            .ok_or(TemplateError::Scheme)?;
        let at = match text.matches(PLACEHOLDER).count() {
            0 => return Err(TemplateError::NoPlaceholder),
            1 => text.find(PLACEHOLDER).unwrap_or_default(),
            _ => return Err(TemplateError::ManyPlaceholders),
        };
        let authority_end = authority_end(text, scheme.len());
        if at < authority_end {
            return Err(TemplateError::PlaceholderInAuthority);
        }
        let in_path = !text[authority_end..at].contains(['?', '#']);
        Ok(Template { text: text.to_owned(), at, in_path })
    }

    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// REQ-324: the address with the text, UTF-8 percent-encoded, in place of `{q}`. Every byte but the
    /// unreserved ones of RFC 3986 is encoded, so the text can change no part of the address but its own.
    ///
    /// `None` when `{q}` is in the path and its segment would be exactly `.` or `..` (`%2E` counts as a dot):
    /// normalizing the address would drop that segment or climb out of it, so this engine offers no search
    /// for that text.
    pub fn url_for(&self, text: &str) -> Option<String> {
        let (before, after) = (&self.text[..self.at], &self.text[self.at + PLACEHOLDER.len()..]);
        let encoded = percent_encode(text);
        if self.in_path {
            let start = before.rfind('/').map_or(0, |i| i + 1);
            let end = after.find(['/', '?', '#']).unwrap_or(after.len());
            let segment = format!("{}{encoded}{}", &before[start..], &after[..end]);
            if matches!(segment.replace("%2E", ".").replace("%2e", ".").as_str(), "." | "..") {
                return None;
            }
        }
        Some(format!("{before}{encoded}{after}"))
    }

    /// The name the engine's search is also found by (K-12): the host without one leading `www.` label and
    /// without its last label, so `www.bing.com` gives `bing` and `www.google.co.uk` gives `google.co` (no list
    /// of public suffixes). A host of one label, or an IPv4 address, is kept whole.
    pub fn lookup_name(&self) -> &str {
        let start = self.text.find("://").map_or(0, |i| i + 3);
        let authority = &self.text[start..authority_end(&self.text, start)];
        let host = authority.rsplit('@').next().unwrap_or_default();
        let host = host.split(':').next().unwrap_or_default();
        let host = match host.get(..4) {
            Some(www) if www.eq_ignore_ascii_case("www.") => &host[4..],
            _ => host,
        };
        match host.rsplit_once('.') {
            Some((rest, _)) if !is_ipv4(host) => rest,
            _ => host,
        }
    }
}

/// Where the host part that starts at `start` ends: at the first `/`, `?` or `#`.
fn authority_end(text: &str, start: usize) -> usize {
    text[start..].find(['/', '?', '#']).map_or(text.len(), |i| start + i)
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
    /// Never blank; only [`Engine::new`] sets it.
    name: String,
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

    pub fn name(&self) -> &str {
        &self.name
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
