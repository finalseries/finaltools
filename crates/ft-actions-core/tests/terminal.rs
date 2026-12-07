//! Opening a terminal (REQ-332, REQ-333, K-17, K-26, SAFE-302).

use ft_actions_core::terminal::{
    join_command_line, launches, split_command_line, CommandError, CustomCommand, Launch, Terminal,
};

fn programs(list: &[Launch]) -> Vec<&str> {
    list.iter().map(|l| l.program.as_str()).collect()
}

fn strings(words: &[&str]) -> Vec<String> {
    words.iter().map(|w| (*w).to_owned()).collect()
}

#[test]
fn req_332_each_preset_and_its_fallbacks() {
    let dir = r"D:\工程 A&B";
    let cases: [(Terminal, &[&str]); 4] = [
        (Terminal::SystemDefault, &["wt.exe", "pwsh.exe", "powershell.exe", "cmd.exe"]),
        (Terminal::WindowsTerminal, &["wt.exe"]),
        (Terminal::PowerShell, &["pwsh.exe", "powershell.exe"]),
        (Terminal::CommandPrompt, &["cmd.exe"]),
    ];
    for (terminal, expected) in cases {
        let list = launches(terminal, "", dir).unwrap();
        assert_eq!(programs(&list), expected, "{terminal:?}");
        for launch in &list {
            assert_eq!(launch.dir, dir, "{terminal:?}: the folder is the start folder");
            assert!(launch.args.iter().all(|a| !a.contains("工程")), "{terminal:?}: the folder is in no argument");
        }
    }
}

#[test]
fn req_332_windows_terminal_opens_in_its_start_folder() {
    let list = launches(Terminal::WindowsTerminal, "", r"D:\a;b").unwrap();
    assert_eq!(list, [Launch { program: "wt.exe".into(), args: strings(&["-d", "."]), dir: r"D:\a;b".into() }]);
}

#[test]
fn req_332_presets_ignore_the_custom_command() {
    assert!(launches(Terminal::CommandPrompt, "not valid", r"D:\x").is_ok());
    assert_eq!(launches(Terminal::Custom, "term.exe", r"D:\x"), Err(CommandError::NoPlaceholder));
}

#[test]
fn req_333_custom_commands_that_are_refused() {
    let cases = [
        ("", CommandError::Empty),
        ("  \t ", CommandError::Empty),
        (r#""" {path}"#, CommandError::Empty),
        ("term.exe", CommandError::NoPlaceholder),
        ("term.exe --cwd {PATH}", CommandError::NoPlaceholder),
        (r"{path}\run.exe", CommandError::PlaceholderInProgram),
        (r#""C:\{path}\t.exe" --cwd {path}"#, CommandError::PlaceholderInProgram),
    ];
    for (line, error) in cases {
        assert_eq!(CustomCommand::parse(line), Err(error), "{line:?}");
    }
}

/// K-26: the folder stays one argument and starts nothing else.
#[test]
fn k26_a_folder_with_an_ampersand_stays_one_argument() {
    let dir = r"D:\a & calc";
    let list = launches(Terminal::Custom, r#""C:\Program Files\Term\term.exe" --cwd {path}"#, dir).unwrap();
    let expected = Launch {
        program: r"C:\Program Files\Term\term.exe".into(),
        args: strings(&["--cwd", dir]),
        dir: dir.into(),
    };
    assert_eq!(list, std::slice::from_ref(&expected));
    let line = expected.command_line();
    assert_eq!(line, r#""C:\Program Files\Term\term.exe" --cwd "D:\a & calc""#);
    assert_eq!(split_command_line(&line), strings(&[r"C:\Program Files\Term\term.exe", "--cwd", dir]));
}

/// REQ-333: whatever the folder holds, the program reads it back as one whole argument.
#[test]
fn req_333_every_folder_survives_the_split_and_the_join() {
    let folders = [
        r"D:\plain",
        r"D:\with space",
        r"D:\a&b",
        r"D:\a & calc",
        r"D:\100%",
        r"D:\%PATH%",
        r"D:\it's",
        r#"D:\say "hi""#,
        r"D:\trailing\",
        r"D:\space and trailing\",
        r"D:\two\\",
        r"D:\工程 A&B",
        r"\\host\share\a b",
        r"D:\a^b|c<d>e",
        r"D:\tab	in",
    ];
    let command = r#""C:\Program Files\Term\term.exe" -x --dir={path} "{path}" -y"#;
    for dir in folders {
        let launch = CustomCommand::parse(command).unwrap().launch(dir);
        assert_eq!(launch.args, strings(&["-x", &format!("--dir={dir}"), dir, "-y"]), "{dir:?}");
        assert_eq!(launch.dir, dir);
        let read_back = split_command_line(&launch.command_line());
        let mut expected = vec![launch.program.clone()];
        expected.extend(launch.args.clone());
        assert_eq!(read_back, expected, "{dir:?}");
    }
}

#[test]
fn req_333_windows_terminal_semicolons_are_escaped() {
    for program in ["wt.exe", "WT", r"C:\Users\me\AppData\Local\Microsoft\WindowsApps\wt.exe"] {
        let launch = CustomCommand::parse(&format!("{program} -d {{path}}")).unwrap().launch(r"D:\a;new-tab calc");
        assert_eq!(launch.args, strings(&["-d", r"D:\a\;new-tab calc"]), "{program}");
        assert_eq!(launch.dir, r"D:\a;new-tab calc");
    }
    let other = CustomCommand::parse("term.exe {path}").unwrap().launch(r"D:\a;b");
    assert_eq!(other.args, strings(&[r"D:\a;b"]));
}

#[test]
fn splitting_follows_the_windows_rules() {
    let cases: [(&str, &[&str]); 10] = [
        (r#"prog "a b c" d e"#, &["prog", "a b c", "d", "e"]),
        (r#"prog "ab\"c" "\\" d"#, &["prog", r#"ab"c"#, r"\", "d"]),
        (r#"prog a\\\b d"e f"g h"#, &["prog", r"a\\\b", "de fg", "h"]),
        (r#"prog a\\\"b c d"#, &["prog", r#"a\"b"#, "c", "d"]),
        (r#"prog a\\\\"b c" d e"#, &["prog", r"a\\b c", "d", "e"]),
        (r#"prog "a""b""#, &["prog", r#"a"b"#]),
        (r#"prog "" x"#, &["prog", "", "x"]),
        (r#""C:\Program Files\x\" a"#, &[r"C:\Program Files\x\", "a"]),
        ("  \tprog\t a  ", &["prog", "a"]),
        ("", &[]),
    ];
    for (line, words) in cases {
        assert_eq!(split_command_line(line), strings(words), "{line:?}");
    }
}

#[test]
fn joining_quotes_only_what_needs_it() {
    let cases: [(&str, &str); 8] = [
        ("plain", "plain"),
        (r"D:\a\", r"D:\a\"),
        (r"D:\a b\", r#""D:\a b\\""#),
        (r#"say "hi""#, r#""say \"hi\"""#),
        (r#"a\"b"#, r#""a\\\"b""#),
        ("", r#""""#),
        ("a&b", "a&b"),
        ("中 文", r#""中 文""#),
    ];
    for (arg, quoted) in cases {
        assert_eq!(join_command_line("p", &[arg.to_owned()]), format!("p {quoted}"), "{arg:?}");
    }
    assert_eq!(join_command_line(r"C:\Program Files\t.exe", &[]), r#""C:\Program Files\t.exe""#);
}

/// REQ-333: the custom command is one line. A line break anywhere refuses it.
#[test]
fn req_333_a_custom_command_with_a_line_break_is_refused() {
    for brk in ['\n', '\u{b}', '\u{c}', '\r', '\u{85}', '\u{2028}', '\u{2029}'] {
        let lines = [
            format!("term.exe --cwd{brk}{{path}}"),
            format!("term.exe {{path}}{brk}"),
            format!("{brk}term.exe {{path}}"),
        ];
        for line in lines {
            assert_eq!(CustomCommand::parse(&line), Err(CommandError::LineBreak), "{line:?}");
        }
    }
}

/// An empty program is written as `""`, so the first argument stays an argument.
#[test]
fn joining_an_empty_program_keeps_the_arguments_in_place() {
    let args = strings(&["a", "b c"]);
    let line = join_command_line("", &args);
    assert_eq!(line, r#""" a "b c""#);
    assert_eq!(split_command_line(&line), strings(&["", "a", "b c"]));
}
