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
/// program is installed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Launch {
    /// A file name to find on the system, or the path the custom command gives.
    pub program: String,
    pub args: Vec<String>,
    /// The process's start folder.
    pub dir: String,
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

    /// The folder goes into each argument that holds `{path}`, so it stays inside that one argument whatever
    /// it contains. Windows Terminal reads `;` in its arguments as a command separator, so for `wt` the
    /// folder's `;` is escaped as `\;`.
    pub fn launch(&self, dir: &str) -> Launch {
        let value = if is_windows_terminal(&self.program) { dir.replace(';', r"\;") } else { dir.to_owned() };
        let args = self.args.iter().map(|a| a.replace(PATH_PLACEHOLDER, &value)).collect();
        Launch { program: self.program.clone(), args, dir: dir.to_owned() }
    }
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
    let is = |word: &str, list: &[&str]| list.iter().any(|w| w.eq_ignore_ascii_case(word));

    #[derive(Clone, Copy, PartialEq)]
    enum Next {
        /// Not inside pwsh's own options.
        Code,
        Option,
        Value,
        WorkingDirectory,
    }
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
        next = match next {
            Next::Code => Next::Code,
            Next::Value | Next::WorkingDirectory => Next::Option,
            Next::Option if is(word, SWITCHES) => Next::Option,
            Next::Option if is(word, WITH_VALUE) => Next::Value,
            Next::Option if is(word, WORKING_DIRECTORY) => Next::WorkingDirectory,
            Next::Option => Next::Code,
        };
    }
    Ok(())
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

fn is_windows_terminal(program: &str) -> bool {
    let name = program.rsplit(['\\', '/']).next().unwrap_or_default();
    name.eq_ignore_ascii_case("wt") || name.eq_ignore_ascii_case("wt.exe")
}

/// The launches to try in order for `terminal`, opening in `dir`. `custom` is the custom command line, used
/// only when `terminal` is [`Terminal::Custom`].
///
/// System default tries Windows Terminal, then PowerShell, then Command Prompt; PowerShell tries PowerShell 7,
/// then Windows PowerShell 5.1.
pub fn launches(terminal: Terminal, custom: &str, dir: &str) -> Result<Vec<Launch>, CommandError> {
    let preset = |program: &str, args: &[&str]| Launch {
        program: program.to_owned(),
        args: args.iter().map(|a| (*a).to_owned()).collect(),
        dir: dir.to_owned(),
    };
    // `-d .` opens Windows Terminal in its own start folder; without it a profile's folder wins.
    let windows_terminal = || preset("wt.exe", &["-d", "."]);
    let powershell = || [preset("pwsh.exe", &[]), preset("powershell.exe", &[])];
    let command_prompt = || preset("cmd.exe", &[]);
    Ok(match terminal {
        Terminal::SystemDefault => {
            let mut all = vec![windows_terminal()];
            all.extend(powershell());
            all.push(command_prompt());
            all
        }
        Terminal::WindowsTerminal => vec![windows_terminal()],
        Terminal::PowerShell => powershell().into(),
        Terminal::CommandPrompt => vec![command_prompt()],
        Terminal::Custom => vec![CustomCommand::parse(custom)?.launch(dir)],
    })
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
