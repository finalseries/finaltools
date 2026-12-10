//! Opening a terminal in a folder (REQ-332, REQ-333, SAFE-302).
//!
//! A launch is a program, its arguments and a start folder, never one shell string. The presets pass the
//! folder only as the start folder; a custom command puts it in the one argument that holds `{path}`.

use serde::{Deserialize, Serialize};

use crate::is_one_line;

/// The 终端 setting (spec 2.8).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Terminal {
    #[default]
    #[serde(rename = "system-default")]
    SystemDefault,
    #[serde(rename = "windows-terminal")]
    WindowsTerminal,
    #[serde(rename = "powershell")]
    PowerShell,
    #[serde(rename = "command-prompt")]
    CommandPrompt,
    #[serde(rename = "custom")]
    Custom,
}

/// One way to start the terminal. The caller tries a list of them in order and starts the first whose
/// program is installed. Its `Debug` prints neither the program, the arguments nor the folder.
#[derive(Clone, PartialEq, Eq)]
pub struct Launch {
    /// A file name to find on the system, or the path the custom command gives.
    pub program: String,
    pub args: Vec<String>,
    /// The process's start folder.
    pub dir: String,
}

impl std::fmt::Debug for Launch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Launch").field("args", &self.args.len()).finish_non_exhaustive()
    }
}

impl Launch {
    /// The command line to start it with: [`join_command_line`] of the program and arguments.
    pub fn command_line(&self) -> String {
        join_command_line(&self.program, &self.args)
    }
}

/// The custom command's placeholder for the start folder.
pub const PATH_PLACEHOLDER: &str = "{path}";

/// Why a custom command was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandError {
    /// A line break: the command is one line (REQ-333).
    LineBreak,
    /// No program: nothing but white space, or an empty quoted program.
    Empty,
    /// No argument holds `{path}`.
    NoPlaceholder,
    /// `{path}` in the program: the program run would depend on the folder (SAFE-302).
    PlaceholderInProgram,
    /// `{path}` where a shell reads it as code: the folder could run a command (SAFE-302, K-26). `preset` is
    /// the built-in choice that starts that shell in the folder.
    PathGivenToShell { preset: Terminal },
}

/// A custom command line split into its program and arguments, with `{path}` in at least one argument.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CustomCommand {
    program: String,
    args: Vec<String>,
}

impl CustomCommand {
    pub fn parse(line: &str) -> Result<CustomCommand, CommandError> {
        if !is_one_line(line) {
            return Err(CommandError::LineBreak);
        }
        let mut words = split_command_line(line).into_iter();
        let program = words.next().filter(|p| !p.is_empty()).ok_or(CommandError::Empty)?;
        if program.contains(PATH_PLACEHOLDER) {
            return Err(CommandError::PlaceholderInProgram);
        }
        let args: Vec<String> = words.collect();
        if !args.iter().any(|a| a.contains(PATH_PLACEHOLDER)) {
            return Err(CommandError::NoPlaceholder);
        }
        refuse_path_given_to_shell(&program, &args)?;
        Ok(CustomCommand { program, args })
    }

    /// The program word as stored, before `%NAME%` expansion and identification.
    pub fn program(&self) -> &str {
        &self.program
    }

    /// The launch for the identified file `s` opening in `dir`, decided when it runs (section 4 of the PR 5
    /// design). Part one, every program: each `{path}` is replaced inside its own word, so the folder never adds,
    /// ends or splits a word. Part two, programs known to read their arguments again, by `s.name`'s stem: a shell
    /// or launcher takes `{path}` nowhere; pwsh takes it only as its working directory and Windows Terminal only as
    /// a starting directory, where it becomes `.`, the start folder, so the folder's text is not in the line. With
    /// `wt_dot` false (Windows Terminal does not resolve `.` against the start folder), Windows Terminal takes only
    /// the exact line `-d {path}` or `--startingDirectory {path}`, given the folder itself, which must not hold `;`.
    /// Last, no word of the line may hold NUL, which would end a Windows command line early.
    pub fn plan(&self, s: &Started, dir: &str, wt_dot: bool) -> Result<Launch, Refusal> {
        let stem = stem(s.name);
        let args: Vec<String> = if READERS.iter().any(|r| r.eq_ignore_ascii_case(&stem)) {
            return Err(Refusal::PathToReader);
        } else if stem == "pwsh" {
            dot_at(&self.args, &pwsh_places(&self.args)?)
        } else if WINDOWS_TERMINAL.iter().any(|w| w.eq_ignore_ascii_case(&stem)) {
            if wt_dot {
                dot_at(&self.args, &wt_places(&self.args)?)
            } else {
                match self.args.as_slice() {
                    [flag, p] if (flag == "-d" || flag == "--startingDirectory") && p == PATH_PLACEHOLDER => {
                        if dir.contains(';') {
                            return Err(Refusal::Semicolon);
                        }
                        vec![flag.clone(), dir.to_owned()]
                    }
                    _ => return Err(Refusal::TerminalPlace),
                }
            }
        } else {
            self.args.iter().map(|a| a.replace(PATH_PLACEHOLDER, dir)).collect()
        };
        if s.path.contains('\0') || args.iter().any(|a| a.contains('\0')) {
            return Err(Refusal::Nul);
        }
        Ok(Launch { program: s.path.to_owned(), args, dir: dir.to_owned() })
    }
}

/// The file a custom command starts, as identified on disk: its full path, ending in `.exe`, and its file name.
#[derive(Clone, Copy)]
pub struct Started<'a> {
    pub path: &'a str,
    pub name: &'a str,
}

/// Why a custom command did not start when it ran (REQ-333, SAFE-302).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The program word is a network path, a device path, holds a character Windows reads specially, has a part
    /// ending in `.` or a space, or is a relative path with a separator.
    Spelling,
    /// A drive letter and `:` not followed by a separator (`C:x.exe`): relative to that drive's current folder.
    DriveRelative,
    /// A word holds NUL.
    Nul,
    /// The program is not an `.exe` file: a batch file, a script, a shortcut, or no extension.
    NotExe,
    /// `%NAME%` in the program names an undefined variable.
    Undefined,
    /// `{path}` given to a program that reads its arguments again: a shell, a console host or a launcher.
    PathToReader,
    /// `{path}` where pwsh or Windows Terminal does not take it as the starting folder.
    TerminalPlace,
    /// The folder holds `;`, and Windows Terminal would be handed its name.
    Semicolon,
}

/// Programs that read their arguments again as a command line, a shell's code, a script or switches with commas:
/// `{path}` goes nowhere in their line.
const READERS: &[&str] = &[
    "cmd", "powershell", "conhost", "OpenConsole", "wsl", "bash", "sudo", "runas", "explorer", "wscript", "cscript",
    "mshta", "rundll32", "forfiles",
];

/// Windows Terminal's file names.
const WINDOWS_TERMINAL: &[&str] = &["wt", "wtd", "WindowsTerminal"];

/// A file name without a final `.exe`, any case.
fn stem(name: &str) -> String {
    let name = name.rsplit(['\\', '/']).next().unwrap_or_default();
    match name.len().checked_sub(4) {
        Some(cut) if name.is_char_boundary(cut) && name[cut..].eq_ignore_ascii_case(".exe") => name[..cut].to_owned(),
        _ => name.to_owned(),
    }
}

/// `args` with each word at `places` replaced by `.`.
fn dot_at(args: &[String], places: &[usize]) -> Vec<String> {
    args.iter().enumerate().map(|(i, a)| if places.contains(&i) { ".".to_owned() } else { a.clone() }).collect()
}

/// Whether the program word is spelled so that the file it names could differ from the one a reader of the word
/// expects: `Some` with the refusal, `None` when it may be looked for. Applied after `%NAME%` expansion.
pub fn refused_spelling(word: &str) -> Option<Refusal> {
    let sep = |c: char| c == '\\' || c == '/';
    let mut chars = word.chars();
    let (first, second, third) = (chars.next(), chars.next(), chars.next());
    if word.is_empty() || (first.is_some_and(sep) && second.is_some_and(sep)) {
        return Some(Refusal::Spelling);
    }
    let drive = first.is_some_and(|c| c.is_ascii_alphabetic()) && second == Some(':');
    if drive && !third.is_some_and(sep) {
        return Some(Refusal::DriveRelative);
    }
    let rest = if drive { &word[2..] } else { word };
    if rest.contains(':') || word.chars().any(|c| c.is_control() || "*?<>|\"".contains(c)) {
        return Some(Refusal::Spelling);
    }
    if !drive && word.contains(['\\', '/']) {
        return Some(Refusal::Spelling);
    }
    if rest.split(['\\', '/']).any(|p| p.ends_with('.') || p.ends_with(' ')) || rest.ends_with(['\\', '/']) {
        return Some(Refusal::Spelling);
    }
    None
}

/// Keeping the folder one argument does not keep it data when the program reading that argument is a shell
/// that runs it. From the first word whose file name is `cmd`, `powershell` or `pwsh` (any case, `.exe` or
/// not) to the end of the line, the program itself included, `{path}` is refused.
///
/// One exception: the whole value of pwsh's `-WorkingDirectory`, `-wd` or `-wo` (`about_pwsh`), while pwsh
/// is the only shell so far and its own options still run. Those options end at a word that is not one of
/// pwsh's documented switches or options with a value, so `-Command`, `-File`, a script name, or a name pwsh
/// might take as an abbreviation ends them, and whatever follows is code or a script's argument.
fn refuse_path_given_to_shell(program: &str, args: &[String]) -> Result<(), CommandError> {
    let mut shell = None;
    let mut next = Next::Code;
    for word in std::iter::once(program).chain(args.iter().map(String::as_str)) {
        if let Some(preset) = shell {
            if word.contains(PATH_PLACEHOLDER) && !(next == Next::WorkingDirectory && word == PATH_PLACEHOLDER) {
                return Err(CommandError::PathGivenToShell { preset });
            }
        }
        if let Some((preset, is_pwsh)) = shell_of(word) {
            next = if is_pwsh && shell.is_none() { Next::Option } else { Next::Code };
            shell = Some(preset);
            continue;
        }
        next = next.after(word);
    }
    Ok(())
}

/// Where a word stands among pwsh's own options (`about_pwsh`).
#[derive(Clone, Copy, PartialEq)]
enum Next {
    /// Not inside pwsh's own options.
    Code,
    Option,
    Value,
    WorkingDirectory,
}

impl Next {
    /// Where the word after `word` stands. pwsh's options end at a word that is not one of its documented
    /// switches or options with a value.
    fn after(self, word: &str) -> Next {
        const SWITCHES: &[&str] = &[
            "-Interactive", "-i", "-Login", "-l", "-MTA", "-NoExit", "-noe", "-NoLogo", "-nol", "-NonInteractive",
            "-noni", "-NoProfile", "-nop", "-NoProfileLoadTime", "-SSHServerMode", "-sshs", "-STA",
        ];
        const WITH_VALUE: &[&str] = &[
            "-ConfigurationFile", "-ConfigurationName", "-config", "-CustomPipeName", "-ExecutionPolicy", "-ex",
            "-ep", "-InputFormat", "-inp", "-if", "-OutputFormat", "-o", "-of", "-SettingsFile", "-settings",
            "-WindowStyle", "-w",
        ];
        const WORKING_DIRECTORY: &[&str] = &["-WorkingDirectory", "-wd", "-wo"];
        let is = |list: &[&str]| list.iter().any(|w| w.eq_ignore_ascii_case(word));
        match self {
            Next::Code => Next::Code,
            Next::Value | Next::WorkingDirectory => Next::Option,
            Next::Option if is(SWITCHES) => Next::Option,
            Next::Option if is(WITH_VALUE) => Next::Value,
            Next::Option if is(WORKING_DIRECTORY) => Next::WorkingDirectory,
            Next::Option => Next::Code,
        }
    }
}

/// The words of a pwsh line where `{path}` stands as the whole value of its working-directory option, among
/// pwsh's own options. `{path}` anywhere else is code or a script's input.
fn pwsh_places(args: &[String]) -> Result<Vec<usize>, Refusal> {
    let mut places = Vec::new();
    let mut next = Next::Option;
    for (i, word) in args.iter().enumerate() {
        if word.contains(PATH_PLACEHOLDER) {
            if !(next == Next::WorkingDirectory && word == PATH_PLACEHOLDER) {
                return Err(Refusal::PathToReader);
            }
            places.push(i);
        }
        next = next.after(word);
    }
    Ok(places)
}

/// The words of a Windows Terminal line where `{path}` stands as the whole value of `-d` or
/// `--startingDirectory` among a command's options (`wt` command line arguments). A `;` word, or a `;` at a word's
/// start or end, ends a command; a command may start with a subcommand; options follow; the first word that is
/// neither an option nor an option's value starts the child command line, to the end of the command. Refused:
/// `{path}` glued to other text, in the child command line, as another option's value, after an option this walk
/// does not know in the same command, or where that command's `-d` is given again with another value.
fn wt_places(words: &[String]) -> Result<Vec<usize>, Refusal> {
    const SUBCOMMANDS: &[&str] = &[
        "new-tab", "nt", "split-pane", "sp", "focus-tab", "ft", "move-focus", "mf", "move-pane", "mp", "swap-pane",
        "focus-pane", "fp",
    ];
    const WITH_VALUE: &[&str] = &[
        "-w", "--window", "-p", "--profile", "-d", "--startingDirectory", "--title", "--tabColor", "--colorScheme",
        "--pos", "-s", "--size", "-t", "--target",
    ];
    const FLAGS: &[&str] = &[
        "-H", "--horizontal", "-V", "--vertical", "-D", "--duplicate", "-M", "--maximized", "-F", "--fullscreen",
        "-f", "--focus", "--suppressApplicationTitle", "--useApplicationTitle",
    ];
    #[derive(Clone, Copy, PartialEq)]
    enum At {
        Start,
        Options,
        Value { dir: bool },
        Child,
    }
    struct Command<'a> {
        at: At,
        unknown: bool,
        dirs: Vec<&'a str>,
        places: Vec<usize>,
    }
    let fresh = || Command { at: At::Start, unknown: false, dirs: Vec::new(), places: Vec::new() };
    let mut out = Vec::new();
    let mut end = |c: &mut Command| -> Result<(), Refusal> {
        if !c.places.is_empty() && c.dirs.iter().any(|d| *d != c.dirs[0]) {
            return Err(Refusal::TerminalPlace);
        }
        out.append(&mut c.places);
        *c = fresh();
        Ok(())
    };
    let mut c = fresh();
    for (i, word) in words.iter().enumerate() {
        if word.contains(PATH_PLACEHOLDER) && word != PATH_PLACEHOLDER {
            return Err(Refusal::TerminalPlace);
        }
        if word.starts_with(';') {
            end(&mut c)?;
        }
        let body = word.trim_matches(';');
        if !body.is_empty() {
            let path = body == PATH_PLACEHOLDER;
            // A `;` inside the word may end a command too: what follows is taken as the child command line.
            let at = if body.contains(';') && c.at != At::Child { At::Child } else { c.at };
            c.at = match at {
                At::Value { dir } => {
                    if dir {
                        c.dirs.push(body);
                        if path && !c.unknown {
                            c.places.push(i);
                        } else if path {
                            return Err(Refusal::TerminalPlace);
                        }
                    } else if path {
                        return Err(Refusal::TerminalPlace);
                    }
                    At::Options
                }
                At::Start | At::Options if path => return Err(Refusal::TerminalPlace),
                At::Start if SUBCOMMANDS.contains(&body) => At::Options,
                At::Start | At::Options if body == "--" => At::Child,
                At::Start | At::Options if body.starts_with('-') => {
                    if WITH_VALUE.contains(&body) {
                        At::Value { dir: body == "-d" || body == "--startingDirectory" }
                    } else {
                        c.unknown |= !FLAGS.contains(&body);
                        At::Options
                    }
                }
                At::Start | At::Options => At::Child,
                At::Child if path => return Err(Refusal::TerminalPlace),
                At::Child => At::Child,
            };
        }
        if word.ends_with(';') {
            end(&mut c)?;
        }
    }
    end(&mut c)?;
    Ok(out)
}

/// The preset for the shell a word names, and whether it is pwsh.
fn shell_of(word: &str) -> Option<(Terminal, bool)> {
    let name = word.rsplit(['\\', '/']).next().unwrap_or_default().to_ascii_lowercase();
    match name.strip_suffix(".exe").unwrap_or(&name) {
        "cmd" => Some((Terminal::CommandPrompt, false)),
        "powershell" => Some((Terminal::PowerShell, false)),
        "pwsh" => Some((Terminal::PowerShell, true)),
        _ => None,
    }
}

/// The preset launches to try in order for `terminal`, opening in `dir`; [`Terminal::Custom`] has none here (its
/// line is planned with [`CustomCommand::plan`]). The folder is only the start folder, except for Windows Terminal
/// when `wt_dot` is false: then it is given `-d` and the folder, and a folder holding `;` gives no Windows Terminal
/// launch, so the list may be empty.
///
/// System default tries Windows Terminal, then PowerShell, then Command Prompt; PowerShell tries PowerShell 7,
/// then Windows PowerShell 5.1.
pub fn launches(terminal: Terminal, dir: &str, wt_dot: bool) -> Vec<Launch> {
    let preset = |program: &str, args: &[&str]| Launch {
        program: program.to_owned(),
        args: args.iter().map(|a| (*a).to_owned()).collect(),
        dir: dir.to_owned(),
    };
    // `-d .` opens Windows Terminal in its own start folder; without it a profile's folder wins.
    let windows_terminal = || match (wt_dot, dir.contains(';')) {
        (true, _) => Some(preset("wt.exe", &["-d", "."])),
        (false, false) => Some(preset("wt.exe", &["-d", dir])),
        (false, true) => None,
    };
    let powershell = || [preset("pwsh.exe", &[]), preset("powershell.exe", &[])];
    let command_prompt = || preset("cmd.exe", &[]);
    match terminal {
        Terminal::SystemDefault => {
            let mut all: Vec<Launch> = windows_terminal().into_iter().collect();
            all.extend(powershell());
            all.push(command_prompt());
            all
        }
        Terminal::WindowsTerminal => windows_terminal().into_iter().collect(),
        Terminal::PowerShell => powershell().into(),
        Terminal::CommandPrompt => vec![command_prompt()],
        Terminal::Custom => Vec::new(),
    }
}

/// A folder itself, or the folder that holds a file. A drive root keeps its separator (`D:\`); a path with no
/// separator has none.
pub fn start_folder(path: &str, is_folder: bool) -> Option<String> {
    if is_folder {
        return Some(path.to_owned());
    }
    let cut = path.trim_end_matches(['\\', '/']).rfind(['\\', '/'])?;
    let parent = &path[..cut];
    Some(if parent.ends_with(':') { path[..=cut].to_owned() } else { parent.to_owned() })
}

/// Splits a command line the way Windows programs read theirs. The first word, the program, ends at the first
/// space or tab outside double quotes, and backslashes in it are plain. In the arguments, `2n` backslashes
/// before a `"` stand for `n` and the quote opens or closes a quoted part; `2n + 1` stand for `n` and a
/// literal `"`; `""` inside a quoted part is a literal `"`; other backslashes are plain.
pub fn split_command_line(line: &str) -> Vec<String> {
    let mut chars = line.chars().peekable();
    let mut words = Vec::new();
    let is_blank = |c: char| c == ' ' || c == '\t';

    while chars.next_if(|&c| is_blank(c)).is_some() {}
    if chars.peek().is_none() {
        return words;
    }
    let mut program = String::new();
    let mut quoted = false;
    while let Some(c) = chars.next_if(|&c| quoted || !is_blank(c)) {
        if c == '"' {
            quoted = !quoted;
        } else {
            program.push(c);
        }
    }
    words.push(program);

    loop {
        while chars.next_if(|&c| is_blank(c)).is_some() {}
        if chars.peek().is_none() {
            return words;
        }
        let mut word = String::new();
        let mut quoted = false;
        loop {
            let mut backslashes = 0;
            while chars.next_if_eq(&'\\').is_some() {
                backslashes += 1;
            }
            match chars.peek() {
                Some('"') => {
                    word.extend(std::iter::repeat_n('\\', backslashes / 2));
                    chars.next();
                    if backslashes % 2 == 1 || (quoted && chars.next_if_eq(&'"').is_some()) {
                        word.push('"');
                    } else {
                        quoted = !quoted;
                    }
                }
                Some(&c) if quoted || !is_blank(c) => {
                    word.extend(std::iter::repeat_n('\\', backslashes));
                    word.push(c);
                    chars.next();
                }
                _ => {
                    word.extend(std::iter::repeat_n('\\', backslashes));
                    break;
                }
            }
        }
        words.push(word);
    }
}

/// The command line that makes a Windows program read back exactly `program` and `args` (the inverse of
/// [`split_command_line`]). An argument is quoted when it is empty or holds white space or `"`; inside quotes,
/// backslashes before a `"` or before the closing quote are doubled and each `"` is escaped. The program is
/// quoted when it is empty or holds white space; it cannot hold `"`.
pub fn join_command_line(program: &str, args: &[String]) -> String {
    let mut line = if program.is_empty() || program.contains([' ', '\t']) {
        format!("\"{program}\"")
    } else {
        program.to_owned()
    };
    for arg in args {
        line.push(' ');
        if !arg.is_empty() && !arg.contains([' ', '\t', '\n', '\u{b}', '"']) {
            line.push_str(arg);
            continue;
        }
        line.push('"');
        let mut backslashes = 0;
        for c in arg.chars() {
            match c {
                '\\' => backslashes += 1,
                '"' => {
                    line.extend(std::iter::repeat_n('\\', backslashes * 2 + 1));
                    line.push('"');
                    backslashes = 0;
                }
                _ => {
                    line.extend(std::iter::repeat_n('\\', backslashes));
                    line.push(c);
                    backslashes = 0;
                }
            }
        }
        line.extend(std::iter::repeat_n('\\', backslashes * 2));
        line.push('"');
    }
    line
}
