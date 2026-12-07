//! A custom command never hands the folder to a shell as code (REQ-333, SAFE-302, K-26).

use ft_actions_core::terminal::{CommandError, CustomCommand, Terminal};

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

#[test]
fn req_333_the_folder_outside_a_shell_or_as_pwsh_working_directory_is_kept() {
    let dir = r"D:\a & calc";
    let cases: [(&str, &[&str]); 11] = [
        ("wt.exe -d {path}", &["-d", dir]),
        ("wt.exe -d {path} cmd", &["-d", dir, "cmd"]),
        ("wt.exe -d {path} pwsh -NoExit", &["-d", dir, "pwsh", "-NoExit"]),
        ("tool --cwd={path}", &[&format!("--cwd={dir}")]),
        ("pwsh -wd {path}", &["-wd", dir]),
        ("pwsh.exe -WorkingDirectory {path}", &["-WorkingDirectory", dir]),
        ("PWSH -WO {path}", &["-WO", dir]),
        (
            "pwsh -NoExit -NoLogo -ExecutionPolicy Bypass -wd {path}",
            &["-NoExit", "-NoLogo", "-ExecutionPolicy", "Bypass", "-wd", dir],
        ),
        (r#""C:\Program Files\PowerShell\7\pwsh.exe" -NoProfile -wd "{path}""#, &["-NoProfile", "-wd", dir]),
        ("wt pwsh -wd {path}", &["pwsh", "-wd", dir]),
        ("pwsh -wd {path} -c Get-Location", &["-wd", dir, "-c", "Get-Location"]),
    ];
    for (line, args) in cases {
        let launch = CustomCommand::parse(line).map(|c| c.launch(dir));
        assert_eq!(launch.map(|l| l.args), Ok(args.iter().map(|a| (*a).to_owned()).collect()), "{line:?}");
    }
}
