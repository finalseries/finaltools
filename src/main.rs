//! FinalTools launcher. `--data-dir <folder>` chooses where settings, user data and the log live; the default
//! is `%LOCALAPPDATA%\FinalTools\launcher`.
#![windows_subsystem = "windows"]

use std::path::PathBuf;

use ft_launcher_win::app::{run, Options};
use ft_launcher_win::sources::SourceDirs;
use ft_launcher_win::storage::default_data_dir;

/// The second layer in front of the power calls; a `desktop-tests` build has no power calls to guard.
#[cfg(not(feature = "desktop-tests"))]
mod gate;
/// The power calls: in a normal build of the program only, never in a test build (03's power wall).
#[cfg(all(not(test), not(feature = "desktop-tests")))]
mod power;

/// The power calls handed to the launcher: a normal build hands over its own; a test build of this binary has none.
#[cfg(all(not(test), not(feature = "desktop-tests")))]
const POWER: Option<fn(ft_launcher_core::session::Power) -> ft_launcher_core::session::ActionOutcome> = Some(power::run);
#[cfg(all(test, not(feature = "desktop-tests")))]
const POWER: Option<fn(ft_launcher_core::session::Power) -> ft_launcher_core::session::ActionOutcome> = None;

/// Test builds only: the allocator that counts what Rust code holds, for the memory probe.
#[cfg(feature = "desktop-tests")]
#[global_allocator]
static ALLOC: ft_launcher_win::memprobe::Counting = ft_launcher_win::memprobe::Counting;

/// Test builds only: a summon gate that refuses while its file exists.
#[cfg(feature = "desktop-tests")]
struct FileGate(PathBuf);

#[cfg(feature = "desktop-tests")]
impl ft_launcher_core::session::SummonGate for FileGate {
    fn allows_summon(&self) -> bool {
        !self.0.exists()
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let value = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    let data_dir = value("--data-dir").map(PathBuf::from).unwrap_or_else(default_data_dir);
    #[cfg_attr(not(feature = "desktop-tests"), allow(unused_mut))]
    let mut sources = SourceDirs::system();
    #[cfg(feature = "desktop-tests")]
    let opts = {
        // Test builds only: injected source folders (`none` turns a source off), no packaged apps, no input
        // method on the input boxes, a state file for the desktop tests, a gate they control, and smaller work
        // areas.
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
        // The summon gate refuses while this file exists: the do-not-disturb case of WIN-204 and CW-14.
        if let Some(path) = value("--gate-file") {
            opts.gate = Box::new(FileGate(PathBuf::from(path)));
        }
        // Every work area cut to at most this many pixels, `<width>x<height>` (CM-05).
        opts.work_area = value("--work-area").and_then(|v| {
            let (w, h) = v.split_once('x')?;
            Some((w.parse().ok()?, h.parse().ok()?))
        });
        opts
    };
    #[cfg(not(feature = "desktop-tests"))]
    let opts = Options { power: POWER, ..Options::new(data_dir, sources) };
    std::process::exit(run(opts));
}
