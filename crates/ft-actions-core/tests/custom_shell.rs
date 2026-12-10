//! A custom command never hands the folder to a shell as code (REQ-333, SAFE-302, K-26).

use ft_actions_core::terminal::{CommandError, CustomCommand, Launch, Refusal, Started, Terminal};

#[test]
fn req_333_the_folder_given_to_a_shell_as_code_is_refused() {
    let cases = [
        ("cmd /k cd /d {path}", Terminal::CommandPrompt),
        (r#"cmd.exe /c "cd {path}""#, Terminal::CommandPrompt),
        ("CMD.EXE /k pushd {path}", Terminal::CommandPrompt),
        (r"C:\Windows\System32\cmd.exe /k {path}", Terminal::CommandPrompt),
        ("powershell -NoExit -Command Set-Location {path}", Terminal::PowerShell),
        ("powershell.exe -wd {path}", Terminal::PowerShell),
        ("pwsh -Command Set-Location {path}", Terminal::PowerShell),
        (r#"pwsh -c "cd '{path}'""#, Terminal::PowerShell),
        ("pwsh -File {path}", Terminal::PowerShell),
        ("pwsh {path}", Terminal::PowerShell),
        ("pwsh -ExecutionPolicy {path}", Terminal::PowerShell),
        // `-wd` takes the folder only as its whole value, among pwsh's own options.
        (r"pwsh -wd {path}\sub", Terminal::PowerShell),
        ("pwsh -wd:{path}", Terminal::PowerShell),
        ("pwsh -wd x {path}", Terminal::PowerShell),
        ("pwsh -c Get-Item -wd {path}", Terminal::PowerShell),
        ("pwsh -NoExit script.ps1 -wd {path}", Terminal::PowerShell),
        ("pwsh -Comm -wd {path}", Terminal::PowerShell),
        // A shell after Windows Terminal, and one shell inside another.
        ("wt cmd /k cd /d {path}", Terminal::CommandPrompt),
        ("wt.exe -d . pwsh -c cd {path}", Terminal::PowerShell),
        ("cmd /c pwsh -wd {path}", Terminal::PowerShell),
        ("pwsh -c pwsh -wd {path}", Terminal::PowerShell),
        ("pwsh -c cmd /k cd {path}", Terminal::CommandPrompt),
    ];
    for (line, preset) in cases {
        assert_eq!(CustomCommand::parse(line), Err(CommandError::PathGivenToShell { preset }), "{line:?}");
    }
}

/// The settings keep these lines; when they run, Windows Terminal and pwsh get `.` where they take the starting
/// folder and the folder as the start folder, any other program keeps it in its argument, and a line whose
/// `{path}` Windows Terminal would hand to its child command is refused then.
#[test]
fn req_333_the_folder_outside_a_shell_or_as_pwsh_working_directory_is_kept() {
    let dir = r"D:\a & calc";
    type Planned = Result<&'static [&'static str], Refusal>;
    let cases: [(&str, &str, Planned); 11] = [
        ("wt.exe -d {path}", "wt.exe", Ok(&["-d", "."])),
        ("wt.exe -d {path} cmd", "wt.exe", Ok(&["-d", ".", "cmd"])),
        ("wt.exe -d {path} pwsh -NoExit", "wt.exe", Ok(&["-d", ".", "pwsh", "-NoExit"])),
        ("tool --cwd={path}", "tool.exe", Ok(&["--cwd=D:\\a & calc"])),
        ("pwsh -wd {path}", "pwsh.exe", Ok(&["-wd", "."])),
        ("pwsh.exe -WorkingDirectory {path}", "pwsh.exe", Ok(&["-WorkingDirectory", "."])),
        ("PWSH -WO {path}", "pwsh.exe", Ok(&["-WO", "."])),
        (
            "pwsh -NoExit -NoLogo -ExecutionPolicy Bypass -wd {path}",
            "pwsh.exe",
            Ok(&["-NoExit", "-NoLogo", "-ExecutionPolicy", "Bypass", "-wd", "."]),
        ),
        (r#""C:\Program Files\PowerShell\7\pwsh.exe" -NoProfile -wd "{path}""#, "pwsh.exe", Ok(&["-NoProfile", "-wd", "."])),
        ("wt pwsh -wd {path}", "wt.exe", Err(Refusal::TerminalPlace)),
        ("pwsh -wd {path} -c Get-Location", "pwsh.exe", Ok(&["-wd", ".", "-c", "Get-Location"])),
    ];
    for (line, name, args) in cases {
        let path = format!(r"C:\Tools\{name}");
        let launch = CustomCommand::parse(line).map(|c| c.plan(&Started { path: &path, name }, dir, true));
        let expected = args.map(|a| Launch { program: path.clone(), args: a.iter().map(|w| (*w).to_owned()).collect(), dir: dir.into() });
        // Compared by fields: a launch's `Debug` prints none of them.
        let fields = |l: Launch| (l.program, l.args, l.dir);
        assert_eq!(launch.map(|r| r.map(fields)), Ok(expected.map(fields)), "{line:?}");
    }
}
