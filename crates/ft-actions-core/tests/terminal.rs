//! Opening a terminal (REQ-332, REQ-333, K-17, K-26, SAFE-302).

use ft_actions_core::terminal::{
    join_command_line, launches, refused_spelling, split_command_line, start_folder, CommandError, CustomCommand, Launch,
    Refusal, Started, Terminal,
};

fn programs(list: &[Launch]) -> Vec<&str> {
    list.iter().map(|l| l.program.as_str()).collect()
}

/// A launch's fields, compared without its `Debug`, which prints none of them.
fn fields(l: &Launch) -> (String, Vec<String>, String) {
    (l.program.clone(), l.args.clone(), l.dir.clone())
}

fn strings(words: &[&str]) -> Vec<String> {
    words.iter().map(|w| (*w).to_owned()).collect()
}

/// The identified file for a program file name, in a folder of its own.
fn tool(name: &str) -> String {
    format!(r"C:\Tools\{name}")
}

/// A custom line planned for the identified file `name`.
fn plan(line: &str, name: &str, dir: &str, wt_dot: bool) -> Result<Launch, Refusal> {
    let path = tool(name);
    CustomCommand::parse(line).expect("a line the settings accept").plan(&Started { path: &path, name }, dir, wt_dot)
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
    for wt_dot in [true, false] {
        for (terminal, expected) in cases {
            let list = launches(terminal, dir, wt_dot);
            assert_eq!(programs(&list), expected, "{terminal:?} {wt_dot}");
            for launch in &list {
                assert_eq!(launch.dir, dir, "{terminal:?}: the folder is the start folder");
                if wt_dot || launch.program != "wt.exe" {
                    assert!(launch.args.iter().all(|a| !a.contains("工程")), "{terminal:?}: the folder is in no argument");
                } else {
                    assert_eq!(launch.args, strings(&["-d", dir]), "{terminal:?}: Windows Terminal is given the folder");
                }
            }
        }
    }
}

#[test]
fn req_332_windows_terminal_opens_in_its_start_folder() {
    let list = launches(Terminal::WindowsTerminal, r"D:\a;b", true);
    assert_eq!(list.iter().map(fields).collect::<Vec<_>>(), [("wt.exe".into(), strings(&["-d", "."]), r"D:\a;b".into())]);
    assert!(launches(Terminal::WindowsTerminal, r"D:\a;b", false).is_empty());
    assert_eq!(programs(&launches(Terminal::SystemDefault, r"D:\a;b", false)), ["pwsh.exe", "powershell.exe", "cmd.exe"]);
}

#[test]
fn req_332_presets_ignore_the_custom_command() {
    assert_eq!(programs(&launches(Terminal::CommandPrompt, r"D:\x", true)), ["cmd.exe"]);
    assert!(launches(Terminal::Custom, r"D:\x", true).is_empty());
    assert_eq!(CustomCommand::parse("term.exe"), Err(CommandError::NoPlaceholder));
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
    let program = r"C:\Program Files\Term\term.exe";
    for dir in [r"D:\a & calc", r"D:\a&calc"] {
        let line = r#""C:\Program Files\Term\term.exe" --cwd {path}"#;
        let launch = CustomCommand::parse(line).unwrap().plan(&Started { path: program, name: "term.exe" }, dir, true);
        let expected = Launch { program: program.into(), args: strings(&["--cwd", dir]), dir: dir.into() };
        assert_eq!(launch.as_ref().map(fields), Ok(fields(&expected)));
        let line = expected.command_line();
        assert_eq!(split_command_line(&line), strings(&[program, "--cwd", dir]), "{dir:?}");
    }
    let spaced = Launch { program: program.into(), args: strings(&["--cwd", r"D:\a & calc"]), dir: String::new() };
    assert_eq!(spaced.command_line(), r#""C:\Program Files\Term\term.exe" --cwd "D:\a & calc""#);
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
        let launch = plan(command, "term.exe", dir, true).unwrap();
        assert_eq!(launch.args, strings(&["-x", &format!("--dir={dir}"), dir, "-y"]), "{dir:?}");
        assert_eq!(launch.dir, dir);
        let read_back = split_command_line(&launch.command_line());
        let mut expected = vec![launch.program.clone()];
        expected.extend(launch.args.clone());
        assert_eq!(read_back, expected, "{dir:?}");
    }
}

/// Windows Terminal and pwsh get `.` where they take the starting folder, and the folder as the start folder: its
/// text is not in the line, so `;` or anything else in it cannot reach their parsers. Any other program keeps the
/// folder in its argument as it is.
#[test]
fn wt_and_pwsh_get_dot_and_the_start_folder() {
    let dir = r"D:\a;new-tab calc";
    for (line, name) in [("wt.exe -d {path}", "wt.exe"), ("WT -d {path}", "WT.EXE"), ("wtd --startingDirectory {path}", "wtd.exe")] {
        let launch = plan(line, name, dir, true).unwrap();
        assert_eq!(launch.args.last().map(String::as_str), Some("."), "{line}");
        assert_eq!(launch.dir, dir);
        assert!(!launch.command_line().contains("calc"), "{line}");
    }
    let launch = plan("pwsh -NoProfile -wd {path}", "pwsh.exe", dir, true).unwrap();
    assert_eq!((launch.args, launch.dir.as_str()), (strings(&["-NoProfile", "-wd", "."]), dir));
    let other = plan("term.exe {path}", "term.exe", r"D:\a;b", true).unwrap();
    assert_eq!(other.args, strings(&[r"D:\a;b"]));
}

#[test]
fn start_folder_of_file_root_unc_and_bare_name() {
    let cases = [
        (r"D:\资料\周报.txt", false, Some(r"D:\资料")),
        (r"D:\x.txt", false, Some(r"D:\")),
        (r"\\host\share\f.txt", false, Some(r"\\host\share")),
        (r"D:\资料", true, Some(r"D:\资料")),
        ("bare.txt", false, None),
    ];
    for (path, is_folder, folder) in cases {
        assert_eq!(start_folder(path, is_folder).as_deref(), folder, "{path}");
    }
}

#[test]
fn refused_spellings() {
    let refused = [
        "cmd.exe.",
        "cmd.exe ",
        "cmd.exe::$DATA",
        "go.bat.",
        r"C:\dir.\t.exe",
        r"C:\dir \t.exe",
        r"\\host\share\t.exe",
        r"\\?\C:\t.exe",
        r"\\.\C:\t.exe",
        "//host/share/t.exe",
        r"\t.exe",
        r"sub\t.exe",
        r".\t.exe",
        "t*.exe",
        "t?.exe",
        "t<.exe",
        "t|.exe",
        "t\".exe",
        "t\u{1}.exe",
        r"C:\t.exe\",
        "",
    ];
    for word in refused {
        assert_eq!(refused_spelling(word), Some(Refusal::Spelling), "{word:?}");
    }
    for word in [r"C:\Tools\t.exe", "C:/Tools/t.exe", "term.exe", "wt", r"C:\Program Files\T\t.exe"] {
        assert_eq!(refused_spelling(word), None, "{word:?}");
    }
}

#[test]
fn drive_relative_program_is_refused() {
    for word in ["C:x.exe", r"C:..\x.exe", "C:"] {
        assert_eq!(refused_spelling(word), Some(Refusal::DriveRelative), "{word:?}");
    }
    for word in [r"C:\x.exe", "C:/x.exe"] {
        assert_eq!(refused_spelling(word), None, "{word:?}");
    }
}

#[test]
fn nul_in_any_word_is_refused() {
    let path = "C:\\Tools\\t\0.exe";
    let program = CustomCommand::parse("term.exe {path}").unwrap().plan(&Started { path, name: "t.exe" }, r"D:\x", true);
    assert_eq!(program, Err(Refusal::Nul));
    assert_eq!(plan("term.exe --label a\0b {path}", "term.exe", r"D:\x", true), Err(Refusal::Nul));
    assert_eq!(plan("term.exe {path}", "term.exe", "D:\\x\0y", true), Err(Refusal::Nul));
}

/// Programs that read their arguments again take `{path}` nowhere, whatever word named them.
#[test]
fn plan_known_readers() {
    let readers = [
        "cmd.exe", "powershell.exe", "conhost.exe", "OpenConsole.exe", "wsl.exe", "bash.exe", "sudo.exe", "runas.exe",
        "explorer.exe", "wscript.exe", "cscript.exe", "mshta.exe", "rundll32.exe", "forfiles.exe", "CMD.EXE",
    ];
    for name in readers {
        assert_eq!(plan("starter.exe --dir {path}", name, r"D:\x", true), Err(Refusal::PathToReader), "{name}");
    }
    for line in ["pwsh -c cd {path}", "pwsh {path}", r"pwsh -wd {path}\sub"] {
        assert_eq!(plan(&line.replacen("pwsh", "p.exe", 1), "pwsh.exe", r"D:\x", true), Err(Refusal::PathToReader), "{line}");
    }
}

#[test]
fn plan_unknown_program_keeps_one_argument() {
    let dir = r"D:\a & calc";
    let launch = plan("term.exe --cwd {path}", "term.exe", dir, true).unwrap();
    assert_eq!(fields(&launch), (tool("term.exe"), strings(&["--cwd", dir]), dir.into()));
}

#[test]
fn path_inside_a_word_and_twice() {
    let dir = r"D:\x y";
    let launch = plan("term.exe --cwd={path} --log={path}\\log {path}", "term.exe", dir, true).unwrap();
    assert_eq!(launch.args, strings(&[r"--cwd=D:\x y", r"--log=D:\x y\log", dir]));
}

#[test]
fn wt_walk_places() {
    let dir = r"D:\x";
    let kept: [(&str, &[&str]); 7] = [
        ("wt -d {path}", &["-d", "."]),
        ("wt.exe -d {path} pwsh -NoExit", &["-d", ".", "pwsh", "-NoExit"]),
        ("wt nt -p Dev -d {path} ; sp -d {path}", &["nt", "-p", "Dev", "-d", ".", ";", "sp", "-d", "."]),
        ("wt -w 0 --startingDirectory {path}", &["-w", "0", "--startingDirectory", "."]),
        ("wt -d {path} -d {path}", &["-d", ".", "-d", "."]),
        ("wt -M -d {path} ;nt -d {path}", &["-M", "-d", ".", ";nt", "-d", "."]),
        ("wt -d {path} -- cmd", &["-d", ".", "--", "cmd"]),
    ];
    for (line, args) in kept {
        assert_eq!(plan(line, "wt.exe", dir, true).map(|l| l.args), Ok(strings(args)), "{line}");
    }
    let refused = [
        "wt -d {path} -d D:\\y",
        "wt --foo -d {path}",
        "wt -d={path}",
        "wt.exe \"cmd /k cd /d {path}\"",
        "wt {path}",
        "wt ;cmd /k cd /d {path}",
        "wt pwsh -wd {path}",
        "wt -p {path}",
        "wt nt x{path}",
        "wt -d {path}; nt",
        "wt nt -d D:\\y -d {path}",
    ];
    for line in refused {
        assert_eq!(plan(line, "wt.exe", dir, true), Err(Refusal::TerminalPlace), "{line}");
    }
}

#[test]
fn wt_exact_shape_when_dot_fails() {
    for (line, flag) in [("wt -d {path}", "-d"), ("wt.exe --startingDirectory {path}", "--startingDirectory")] {
        let launch = plan(line, "wt.exe", r"D:\工程 A&B", false).unwrap();
        assert_eq!(fields(&launch), (tool("wt.exe"), strings(&[flag, r"D:\工程 A&B"]), r"D:\工程 A&B".into()));
        assert_eq!(plan(line, "wt.exe", r"D:\a;b", false), Err(Refusal::Semicolon), "{line}");
    }
    for line in ["wt -d {path} pwsh", "wt nt -d {path}", "wt -w 0 -d {path}", "wt -d {path} -d {path}"] {
        assert_eq!(plan(line, "wt.exe", r"D:\x", false), Err(Refusal::TerminalPlace), "{line}");
    }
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
fn a_launch_debug_prints_no_program_argument_or_folder() {
    let launch = plan(r"term.exe --label secret-word {path}", "term.exe", r"D:\私人 folder", true).unwrap();
    let shown = format!("{launch:?} {:?} {:?}", Ok::<_, Refusal>(&launch), [&launch]);
    for word in ["term", "secret-word", "私人", "folder", "--label", r"D:\"] {
        assert!(!shown.contains(word), "{word} in {shown}");
    }
    assert!(shown.contains("Launch"), "{shown}");
}

#[test]
fn joining_an_empty_program_keeps_the_arguments_in_place() {
    let args = strings(&["a", "b c"]);
    let line = join_command_line("", &args);
    assert_eq!(line, r#""" a "b c""#);
    assert_eq!(split_command_line(&line), strings(&["", "a", "b c"]));
}
