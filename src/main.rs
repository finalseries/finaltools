//! FinalTools launcher. `--data-dir <folder>` chooses where settings, user data and the log live; the default
//! is `%LOCALAPPDATA%\FinalTools\launcher`.
#![windows_subsystem = "windows"]

use std::path::PathBuf;

use ft_launcher_win::app::{run, Options};
use ft_launcher_win::sources::SourceDirs;
use ft_launcher_win::storage::default_data_dir;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let value = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    let data_dir = value("--data-dir").map(PathBuf::from).unwrap_or_else(default_data_dir);
    #[cfg_attr(not(feature = "desktop-tests"), allow(unused_mut))]
    let mut sources = SourceDirs::system();
    #[cfg(feature = "desktop-tests")]
    let opts = {
        // Test builds only: injected source folders (`none` turns a source off), no packaged apps, no input
        // method on the input boxes, and a state file for the desktop tests.
        use ft_launcher_core::catalog::SourceId;
        use ft_launcher_win::sources::Folder;
        for (name, s) in [
            ("--start-menu-user", SourceId::StartMenuUser),
            ("--start-menu-common", SourceId::StartMenuCommon),
            ("--desktop-user", SourceId::DesktopUser),
            ("--desktop-common", SourceId::DesktopCommon),
        ] {
            if let (Some(v), Some(f)) = (value(name), sources.folder_mut(s)) {
                *f = if v == "none" { Folder::Off } else { Folder::Path(PathBuf::from(v)) };
            }
        }
        if args.iter().any(|a| a == "--no-packaged") {
            sources.packaged = false;
        }
        let mut opts = Options::new(data_dir, sources);
        opts.detach_input_method = args.iter().any(|a| a == "--no-ime");
        opts.state_file = value("--state-file").map(PathBuf::from);
        opts
    };
    #[cfg(not(feature = "desktop-tests"))]
    let opts = Options::new(data_dir, sources);
    std::process::exit(run(opts));
}
