//! Text recognizers (REQ-310, REQ-316 to REQ-318): they trim the text first and look at nothing but the text.

use crate::is_one_line;

/// The address REQ-317 opens when the text is one of the two forms of REQ-316: the text itself when it starts
/// with `http://` or `https://` (any case), otherwise the text after `https://`.
pub fn recognize_url(text: &str) -> Option<String> {
    let text = text.trim();
    if !is_one_line(text) || text.chars().any(char::is_whitespace) {
        return None;
    }
    for scheme in ["http://", "https://"] {
        if text.get(..scheme.len()).is_some_and(|p| p.eq_ignore_ascii_case(scheme)) {
            return (text.len() > scheme.len()).then(|| text.to_owned());
        }
    }
    let authority = text.split('/').next().unwrap_or_default();
    let (host, port) = match authority.split_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (authority, None),
    };
    (is_host(host) && port.is_none_or(is_port)).then(|| format!("https://{text}"))
}

/// Host names are ASCII: a label of Han or other non-ASCII letters is not one.
fn is_host(host: &str) -> bool {
    host.eq_ignore_ascii_case("localhost") || is_ipv4(host) || is_domain(host)
}

fn is_domain(host: &str) -> bool {
    let labels: Vec<&str> = host.split('.').collect();
    let label_ok =
        |l: &&str| !l.is_empty() && !l.starts_with('-') && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
    let top_ok = |l: &&str| l.len() >= 2 && l.bytes().all(|b| b.is_ascii_alphabetic());
    labels.len() >= 2 && labels.iter().all(label_ok) && labels.last().is_some_and(top_ok)
}

/// Four parts of one to three digits, each at most 255.
pub(crate) fn is_ipv4(host: &str) -> bool {
    let parts: Vec<&str> = host.split('.').collect();
    parts.len() == 4 && parts.iter().all(|p| is_number(p, 3) && p.parse::<u8>().is_ok())
}

/// One to five digits, at most 65535.
fn is_port(port: &str) -> bool {
    is_number(port, 5) && port.parse::<u16>().is_ok()
}

fn is_number(text: &str, max_digits: usize) -> bool {
    (1..=max_digits).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_digit())
}

/// The four forms of REQ-318.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PathForm {
    /// `D:\资料` or `D:/资料`.
    Drive,
    /// `\\主机\共享`.
    Network,
    /// `~`, `~\…` or `~/…`: the user's own folder.
    Home,
    /// `%名称%…`: the value of that environment variable.
    Variable,
}

pub fn recognize_path(text: &str) -> Option<PathForm> {
    let text = text.trim();
    if !is_one_line(text) {
        return None;
    }
    let b = text.as_bytes();
    if b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && matches!(b[2], b'\\' | b'/') {
        return Some(PathForm::Drive);
    }
    if let Some(rest) = text.strip_prefix(r"\\") {
        let mut parts = rest.split('\\');
        let host = parts.next().unwrap_or_default();
        let share = parts.next().unwrap_or_default();
        return (!host.is_empty() && !share.is_empty()).then_some(PathForm::Network);
    }
    if text == "~" || text.starts_with(r"~\") || text.starts_with("~/") {
        return Some(PathForm::Home);
    }
    let name_len = text.strip_prefix('%').and_then(|rest| rest.find('%'));
    name_len.is_some_and(|n| n > 0).then_some(PathForm::Variable)
}

/// The path a REQ-318 text names: `~` becomes `home`, a leading `%名称%` becomes `variable(名称)`, and the other
/// forms stay as written. `None` when the text is not a path or the variable has no value. Only the leading
/// variable is expanded; `%` later in the text is part of a name. `variable` decides case-sensitivity.
pub fn expand_path(text: &str, home: &str, variable: impl Fn(&str) -> Option<String>) -> Option<String> {
    let text = text.trim();
    match recognize_path(text)? {
        PathForm::Drive | PathForm::Network => Some(text.to_owned()),
        PathForm::Home if text == "~" => Some(home.to_owned()),
        PathForm::Home => Some(format!("{}{}", home.trim_end_matches(['\\', '/']), &text[1..])),
        PathForm::Variable => {
            let (name, rest) = text[1..].split_once('%')?;
            Some(variable(name)? + rest)
        }
    }
}
