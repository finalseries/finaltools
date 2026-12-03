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
        let folder = |name: &str, default: Option<PathBuf>| match value(name) {
            Some(v) if v == "none" => None,
            Some(v) => Some(PathBuf::from(v)),
            None => default,
        };
        sources.start_menu_user = folder("--start-menu-user", sources.start_menu_user.take());
        sources.start_menu_common = folder("--start-menu-common", sources.start_menu_common.take());
        sources.desktop_user = folder("--desktop-user", sources.desktop_user.take());
        sources.desktop_common = folder("--desktop-common", sources.desktop_common.take());
        if args.iter().any(|a| a == "--no-packaged") {
            sources.packaged = false;
        }
        Options {
            data_dir,
            sources,
            detach_input_method: args.iter().any(|a| a == "--no-ime"),
            state_file: value("--state-file").map(PathBuf::from),
        }
    };
    #[cfg(not(feature = "desktop-tests"))]
    let opts = Options { data_dir, sources };
    std::process::exit(run(opts));
}
