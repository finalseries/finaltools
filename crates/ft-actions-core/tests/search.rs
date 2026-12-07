//! Web search templates and addresses (REQ-321, REQ-322, REQ-324, K-11, SAFE-302).

use ft_actions_core::search::{default_engines, Engine, EngineError, Template, TemplateError};

#[test]
fn req_321_templates_that_are_accepted() {
    for text in [
        "https://www.bing.com/search?q={q}",
        "http://localhost:8080/?q={q}",
        "HTTPS://example.com/s?q={q}&lang=zh",
        "https://en.wikipedia.org/wiki/Special:Search/{q}",
    ] {
        assert_eq!(Template::parse(text).map(|t| t.as_str().to_owned()), Ok(text.to_owned()), "{text:?}");
    }
}

#[test]
fn req_321_templates_that_are_refused_and_why() {
    let cases = [
        ("", TemplateError::Scheme),
        ("www.bing.com/search?q={q}", TemplateError::Scheme),
        ("ftp://example.com/{q}", TemplateError::Scheme),
        ("https:/example.com/{q}", TemplateError::Scheme),
        (" https://example.com/{q}", TemplateError::Scheme),
        ("https://example.com/search", TemplateError::NoPlaceholder),
        ("https://example.com/search?q={Q}", TemplateError::NoPlaceholder),
        ("https://example.com/search?q={ q }", TemplateError::NoPlaceholder),
        ("https://example.com/{q}?q={q}", TemplateError::ManyPlaceholders),
        ("https://example.com/?q={q}{q}", TemplateError::ManyPlaceholders),
    ];
    for (text, error) in cases {
        assert_eq!(Template::parse(text), Err(error), "{text:?}");
    }
}

#[test]
fn req_321_an_engine_needs_a_name_and_a_valid_template() {
    assert_eq!(Engine::new("  ", "https://x.com/?q={q}", true), Err(EngineError::EmptyName));
    assert_eq!(Engine::new("X", "x.com/?q={q}", true), Err(EngineError::Template(TemplateError::Scheme)));
    let engine = Engine::new("X", "https://x.com/?q={q}", false).unwrap();
    assert_eq!((engine.name(), engine.template.as_str(), engine.enabled), ("X", "https://x.com/?q={q}", false));
}

#[test]
fn req_322_the_default_list() {
    let engines: Vec<(String, String, bool)> = default_engines()
        .into_iter()
        .map(|e| (e.name().to_owned(), e.template.as_str().to_owned(), e.enabled))
        .collect();
    let expected = [
        ("必应", "https://www.bing.com/search?q={q}"),
        ("Google", "https://www.google.com/search?q={q}"),
        ("百度", "https://www.baidu.com/s?wd={q}"),
    ]
    .map(|(n, t)| (n.to_owned(), t.to_owned(), true));
    assert_eq!(engines, expected);
}

/// Every value of `key` in the address's query, percent-decoded.
fn query_value(url: &str, key: &str) -> Vec<String> {
    let query = url.split_once('?').map_or("", |(_, q)| q);
    let query = query.split('#').next().unwrap_or_default();
    query.split('&').filter_map(|pair| pair.split_once('=')).filter(|(k, _)| *k == key).map(|(_, v)| decode(v)).collect()
}

fn decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            out.push(u8::from_str_radix(&value[i + 1..i + 3], 16).unwrap());
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).unwrap()
}

#[test]
fn k11_the_query_value_is_exactly_the_text() {
    let bing = Template::parse("https://www.bing.com/search?q={q}").unwrap();
    let url = bing.url_for("a&b #1 中文").unwrap();
    assert_eq!(url, "https://www.bing.com/search?q=a%26b%20%231%20%E4%B8%AD%E6%96%87");
    assert_eq!(query_value(&url, "q"), ["a&b #1 中文"]);
    assert_eq!(url.matches('&').count() + url.matches('#').count(), 0, "no other parameter or fragment");
}

#[test]
fn req_324_every_special_character_is_only_searched_for() {
    let baidu = Template::parse("https://www.baidu.com/s?wd={q}").unwrap();
    let cases = [
        ("&", "%26"),
        ("#", "%23"),
        ("?", "%3F"),
        ("%", "%25"),
        (" ", "%20"),
        ("\n", "%0A"),
        ("\r\n", "%0D%0A"),
        ("+", "%2B"),
        ("=", "%3D"),
        ("/", "%2F"),
        ("é", "%C3%A9"),
        ("中", "%E4%B8%AD"),
        ("😀", "%F0%9F%98%80"),
        ("aZ09-._~", "aZ09-._~"),
        ("q={q}", "q%3D%7Bq%7D"),
    ];
    for (text, encoded) in cases {
        let url = baidu.url_for(text).unwrap();
        assert_eq!(url, format!("https://www.baidu.com/s?wd={encoded}"), "{text:?}");
        assert_eq!(query_value(&url, "wd"), [text], "{text:?}");
    }
}

#[test]
fn req_324_the_text_fills_the_placeholder_wherever_it_sits() {
    let wiki = Template::parse("https://en.wikipedia.org/wiki/Special:Search/{q}").unwrap();
    assert_eq!(wiki.url_for("a/b?c").unwrap(), "https://en.wikipedia.org/wiki/Special:Search/a%2Fb%3Fc");
    let tail = Template::parse("https://example.com/s?q={q}&lang=zh").unwrap();
    assert_eq!(tail.url_for("x&lang=en").unwrap(), "https://example.com/s?q=x%26lang%3Den&lang=zh");
}

/// SAFE-302: the search text must not choose where the address goes, so `{q}` may not sit in the host part.
#[test]
fn req_321_a_placeholder_in_the_host_part_is_refused() {
    for text in [
        "https://{q}.a.example/",
        "https://a{q}/s",
        "https://{q}",
        "http://a.example:{q}/",
        "https://user{q}@a.example/",
    ] {
        assert_eq!(Template::parse(text), Err(TemplateError::PlaceholderInAuthority), "{text:?}");
    }
}

/// REQ-324: a path segment that is exactly `.` or `..` would be dropped or climb a level once the address
/// is normalized, losing the search text and a fixed segment, so that engine offers nothing for that text.
#[test]
fn req_324_a_dot_segment_in_the_path_gives_no_address() {
    let cases = [
        ("https://x/find/{q}/view", "..", None),
        ("https://x/find/{q}/view", ".", None),
        ("https://x/find/{q}", "..", None),
        ("https://x/find/{q}?lang=zh", "..", None),
        ("https://x/find/{q}#top", ".", None),
        ("https://x/a/.{q}/b", ".", None),
        ("https://x/a/%2E{q}/b", ".", None),
        ("https://x/find/{q}/view", "...", Some("https://x/find/.../view")),
        ("https://x/find/{q}/view", "a..", Some("https://x/find/a../view")),
        ("https://x/find/{q}/view", "../x", Some("https://x/find/..%2Fx/view")),
        ("https://x/find/{q}/view", "%2E%2E", Some("https://x/find/%252E%252E/view")),
        ("https://x/find/v{q}/view", "..", Some("https://x/find/v../view")),
        // In the query or the fragment a dot is only text.
        ("https://x/s?q={q}", "..", Some("https://x/s?q=..")),
        ("https://x/s/view?q={q}", ".", Some("https://x/s/view?q=.")),
        ("https://x/s#{q}", "..", Some("https://x/s#..")),
    ];
    for (template, text, url) in cases {
        assert_eq!(Template::parse(template).unwrap().url_for(text).as_deref(), url, "{template} {text:?}");
    }
}

/// K-12: the template's host without one leading `www.` label and without its last label, with no list of
/// public suffixes; a host of one label and an IPv4 address stay whole (the operator's decision of
/// 2026-12-07).
#[test]
fn k12_the_lookup_name_of_a_template() {
    let cases = [
        ("https://www.bing.com/search?q={q}", "bing"),
        ("https://www.google.com/search?q={q}", "google"),
        ("https://www.baidu.com/s?wd={q}", "baidu"),
        ("https://duckduckgo.com/?q={q}", "duckduckgo"),
        ("https://search.example.org/?q={q}", "search.example"),
        ("https://www.google.co.uk/search?q={q}", "google.co"),
        ("https://WWW.Bing.com/search?q={q}", "Bing"),
        ("https://www.www.example.com/?q={q}", "www.example"),
        ("http://localhost:8080/?q={q}", "localhost"),
        ("http://192.168.1.1/s?q={q}", "192.168.1.1"),
        ("https://user@search.example.org:8443/?q={q}", "search.example"),
        ("https://en.wikipedia.org/wiki/Special:Search/{q}", "en.wikipedia"),
    ];
    for (template, lookup) in cases {
        assert_eq!(Template::parse(template).unwrap().lookup_name(), lookup, "{template}");
    }
}
