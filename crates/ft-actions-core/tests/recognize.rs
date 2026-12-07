//! The recognizers of REQ-310, REQ-316 to REQ-318 and REQ-320.

use ft_actions_core::recognize::{expand_path, recognize_path, recognize_url, PathForm};
use ft_actions_core::registry::{ContentKind, CONTENT};

#[test]
fn req_316_317_urls_and_the_address_each_opens() {
    let cases = [
        // ① a scheme, any case, with something after it: opened as written.
        ("http://x", "http://x"),
        ("https://example.com/a?b", "https://example.com/a?b"),
        ("HTTPS://Example.com/A", "HTTPS://Example.com/A"),
        ("hTtP://localhost:8080", "hTtP://localhost:8080"),
        // ② no scheme: https:// goes in front (REQ-317, K-06).
        ("github.com/rust-lang", "https://github.com/rust-lang"),
        ("  github.com/rust-lang \n", "https://github.com/rust-lang"),
        ("example.com:8080/path?q=1#top", "https://example.com:8080/path?q=1#top"),
        ("a-b.example.co", "https://a-b.example.co"),
        ("a-.example.com", "https://a-.example.com"),
        ("xn--fiqs8s.cn", "https://xn--fiqs8s.cn"),
        ("readme.txt", "https://readme.txt"),
        ("localhost", "https://localhost"),
        ("LocalHost:3000/", "https://LocalHost:3000/"),
        ("192.168.1.1", "https://192.168.1.1"),
        ("10.0.0.1:65535/x", "https://10.0.0.1:65535/x"),
        ("0.0.0.0", "https://0.0.0.0"),
    ];
    for (text, address) in cases {
        assert_eq!(recognize_url(text).as_deref(), Some(address), "{text:?}");
    }
}

#[test]
fn req_316_texts_that_are_not_urls() {
    let cases = [
        "",
        "   ",
        "http://",
        "https://",
        "https:// x",
        "ftp://example.com",
        "file:///C:/x",
        "mailto:a@b.com",
        "user@example.com",
        // K-07.
        "3.14",
        "v1.2",
        "hello world.com",
        "example",
        "-a.com",
        "a..com",
        "example.com.",
        ".example.com",
        "example.c",
        "example.c0m",
        "example.com?x",
        "example.com#x",
        "example.com:",
        "example.com:abc",
        "example.com:65536",
        "example.com:123456",
        "256.1.1.1",
        "1.2.3",
        "1.2.3.4.5",
        "+1.2.3.4",
        "1.2.3.4:+80",
        "你好.世界",
        "第一章.笔记",
        "例子.com",
        "example.com\n/x",
        "localhost.",
    ];
    for text in cases {
        assert_eq!(recognize_url(text), None, "{text:?}");
    }
}

#[test]
fn req_318_the_four_path_forms() {
    let cases = [
        (r"D:\资料", PathForm::Drive),
        ("d:/资料", PathForm::Drive),
        (r"D:\", PathForm::Drive),
        (r"  D:\a & calc  ", PathForm::Drive),
        (r"Z:\不存在", PathForm::Drive),
        (r"\\主机\共享", PathForm::Network),
        (r"\\host\share\sub dir", PathForm::Network),
        ("~", PathForm::Home),
        (r"~\Documents", PathForm::Home),
        ("~/Documents", PathForm::Home),
        ("%APPDATA%", PathForm::Variable),
        (r"%APPDATA%\Microsoft", PathForm::Variable),
        ("%ProgramFiles(x86)%", PathForm::Variable),
    ];
    for (text, form) in cases {
        assert_eq!(recognize_path(text), Some(form), "{text:?}");
    }
}

#[test]
fn req_318_texts_that_are_not_paths() {
    let cases = [
        "",
        "D:",
        "D:资料",
        r"1:\x",
        r"中:\x",
        r"\\host",
        r"\\host\",
        r"\\\share",
        r"\\",
        "~user",
        "~~",
        "%%",
        "%%x",
        "%APPDATA",
        "50%",
        "/usr/bin",
        r"资料\周报",
        "D:\\a\nE:\\b",
        "~\r\nx",
        "%A%\nx",
    ];
    for text in cases {
        assert_eq!(recognize_path(text), None, "{text:?}");
    }
}

#[test]
fn req_310_a_path_that_does_not_exist_is_still_a_path() {
    assert_eq!(recognize_path(r"Q:\nowhere\at\all.txt"), Some(PathForm::Drive));
    assert_eq!(recognize_url("no-such-host.invalid"), Some("https://no-such-host.invalid".to_owned()));
}

#[test]
fn req_318_expanding_home_and_variables() {
    let home = r"C:\Users\me";
    let env = |name: &str| match name {
        "APPDATA" => Some(r"C:\Users\me\AppData\Roaming".to_owned()),
        "A" => Some("D:".to_owned()),
        _ => None,
    };
    let cases = [
        ("~", Some(r"C:\Users\me")),
        (r"~\Documents", Some(r"C:\Users\me\Documents")),
        ("~/Documents", Some(r"C:\Users\me/Documents")),
        (r"  ~\x  ", Some(r"C:\Users\me\x")),
        (r"%APPDATA%\Microsoft", Some(r"C:\Users\me\AppData\Roaming\Microsoft")),
        ("%APPDATA%", Some(r"C:\Users\me\AppData\Roaming")),
        // Only the leading variable is expanded.
        (r"%A%\%APPDATA%", Some(r"D:\%APPDATA%")),
        (r"%NOPE%\x", None),
        (r"D:\a & calc", Some(r"D:\a & calc")),
        (r"\\host\share", Some(r"\\host\share")),
        ("not a path", None),
    ];
    for (text, expanded) in cases {
        assert_eq!(expand_path(text, home, env).as_deref(), expanded, "{text:?}");
    }
    assert_eq!(expand_path(r"~\x", r"C:\Users\me\", env).as_deref(), Some(r"C:\Users\me\x"));
}

/// REQ-320 asks for both actions, in a fixed order, when one text is both a URL and a path. The forms of
/// REQ-316 and REQ-318 never overlap: every path form starts with `X:\`, `X:/`, `\\`, `~` or `%`, none of
/// which a URL can start with. The fixed order (open URL, then go to path) is the order of the action table.
#[test]
fn req_320_texts_close_to_both_forms_are_one_or_neither() {
    let cases = [
        ("c:/x", None, Some(PathForm::Drive)),
        ("c:80/x", None, None),
        (r"\\example.com\share", None, Some(PathForm::Network)),
        ("~example.com", None, None),
        ("%example.com%", None, Some(PathForm::Variable)),
        ("http://D:/x", Some("http://D:/x"), None),
        (r"D:\example.com", None, Some(PathForm::Drive)),
        ("localhost:80", Some("https://localhost:80"), None),
        ("a.bc:1/~", Some("https://a.bc:1/~"), None),
    ];
    for (text, url, path) in cases {
        assert_eq!((recognize_url(text).as_deref(), recognize_path(text)), (url, path), "{text:?}");
    }
}

/// REQ-320's fixed order: open URL, then go to path.
#[test]
fn req_320_open_url_shows_before_go_to_path() {
    let order: Vec<ContentKind> = CONTENT.iter().map(|row| row.kind).collect();
    let at = |kind| order.iter().position(|k| *k == kind).unwrap();
    assert!(at(ContentKind::OpenUrl) < at(ContentKind::GoToPath), "{order:?}");
}

/// REQ-316 and REQ-318 ask for one line. Every character that ends a line splits it, Unicode's included.
#[test]
fn req_316_318_a_line_break_of_any_kind_is_not_one_line() {
    for brk in ['\n', '\u{b}', '\u{c}', '\r', '\u{85}', '\u{2028}', '\u{2029}'] {
        for text in ["D:/a{}b", r"\h\s{}x", "~/a{}b", "%A%{}b"] {
            let text = text.replace("{}", &brk.to_string());
            assert_eq!(recognize_path(&text), None, "{text:?}");
        }
        let url = format!("example.com/a{brk}b");
        assert_eq!(recognize_url(&url), None, "{url:?}");
    }
}
