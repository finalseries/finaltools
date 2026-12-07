//! The second layer in front of the power calls (03's REQ-312 to REQ-314). The wall is that no test build contains
//! them: `src/power.rs` is compiled into a normal build of the program only. This layer covers what the wall
//! cannot: a normally built program started from where cargo put it, or by cargo. Such a copy is a development
//! build and refuses every power action. A copy moved to a folder of its own passes, which is how the operator
//! checks the calls by hand.

use std::path::Path;

/// Why this copy of the program does not run power actions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Refusal {
    /// The program's own path could not be resolved.
    Unresolved,
    /// The program's path is not absolute.
    Relative,
    /// Cargo's variables are set: cargo started it.
    CargoVariables,
    /// A folder above it holds `CACHEDIR.TAG`, as cargo's `target` folder does.
    CacheFolder,
    /// Its folder, or the folder above, is a cargo profile folder.
    BuildFolder,
}

impl Refusal {
    /// For the log: why, without any path.
    pub(crate) fn reason(self) -> &'static str {
        match self {
            Refusal::Unresolved => "its own path could not be resolved",
            Refusal::Relative => "its own path is not absolute",
            Refusal::CargoVariables => "cargo's variables are set",
            Refusal::CacheFolder => "a folder above it is tagged as a build cache",
            Refusal::BuildFolder => "it lies in a cargo build folder",
        }
    }
}

/// What every cargo profile folder holds (`target\debug`, `target\release`, a custom profile's), whatever the
/// package builds: `deps`, the compiled crates and test programs, and `.fingerprint`, cargo's records of what is up to
/// date. `build` and `incremental` appear only with build scripts or incremental builds, so they are not asked for;
/// either name alone is a common folder name, so both must be there.
const BUILD_FOLDERS: [&str; 2] = [".fingerprint", "deps"];

/// Whether a program at `exe` (its real path: links and junctions resolved) may run power actions. `exists` says
/// whether a path exists; `cargo_variables` whether `CARGO` or `CARGO_MANIFEST_DIR` is set.
pub(crate) fn may_power(exe: &Path, exists: impl Fn(&Path) -> bool, cargo_variables: bool) -> Result<(), Refusal> {
    if cargo_variables {
        return Err(Refusal::CargoVariables);
    }
    if !exe.is_absolute() {
        return Err(Refusal::Relative);
    }
    let folder = exe.parent().ok_or(Refusal::Relative)?;
    // A test program lies in `deps`, one below the profile folder.
    for f in [Some(folder), folder.parent()].into_iter().flatten() {
        if BUILD_FOLDERS.iter().all(|b| exists(&f.join(b))) {
            return Err(Refusal::BuildFolder);
        }
    }
    if folder.ancestors().any(|a| exists(&a.join("CACHEDIR.TAG"))) {
        return Err(Refusal::CacheFolder);
    }
    Ok(())
}

/// [`may_power`] for this process. A path whose existence cannot be told counts as there, so a doubt refuses.
#[cfg(not(test))]
pub(crate) fn this_process() -> Result<(), Refusal> {
    let cargo_variables = ["CARGO", "CARGO_MANIFEST_DIR"].iter().any(|v| std::env::var_os(v).is_some());
    let exe = std::env::current_exe().and_then(std::fs::canonicalize).map_err(|_| Refusal::Unresolved)?;
    let exists = |p: &Path| match std::fs::symlink_metadata(p) {
        Ok(_) => true,
        Err(e) => e.kind() != std::io::ErrorKind::NotFound,
    };
    may_power(&exe, exists, cargo_variables)
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::path::{Path, PathBuf};

    use super::{may_power, Refusal};

    fn disk(paths: &[&str]) -> impl Fn(&Path) -> bool {
        let set: HashSet<PathBuf> = paths.iter().map(PathBuf::from).collect();
        move |p: &Path| set.contains(p)
    }

    #[test]
    fn a_cargo_build_folder_closes_the_gate() {
        let release = disk(&[r"C:\w\target\release\.fingerprint", r"C:\w\target\release\deps", r"C:\w\target\release\build"]);
        assert_eq!(may_power(Path::new(r"C:\w\target\release\finaltools.exe"), &release, false), Err(Refusal::BuildFolder));
        let debug = disk(&[r"C:\w\target\debug\.fingerprint", r"C:\w\target\debug\deps"]);
        assert_eq!(may_power(Path::new(r"C:\w\target\debug\finaltools.exe"), &debug, false), Err(Refusal::BuildFolder));
        assert_eq!(may_power(Path::new(r"C:\w\target\debug\deps\finaltools-0123.exe"), &debug, false), Err(Refusal::BuildFolder), "a test program");
        let custom = disk(&[r"D:\out\x86_64-pc-windows-msvc\fast\.fingerprint", r"D:\out\x86_64-pc-windows-msvc\fast\deps"]);
        assert_eq!(may_power(Path::new(r"D:\out\x86_64-pc-windows-msvc\fast\finaltools.exe"), &custom, false), Err(Refusal::BuildFolder));
        let verbatim = disk(&[r"\\?\C:\w\target\release\.fingerprint", r"\\?\C:\w\target\release\deps"]);
        assert_eq!(may_power(Path::new(r"\\?\C:\w\target\release\finaltools.exe"), &verbatim, false), Err(Refusal::BuildFolder), "a resolved path");
    }

    #[test]
    fn a_cache_tag_above_closes_it() {
        let tagged = disk(&[r"C:\w\target\CACHEDIR.TAG"]);
        for exe in [r"C:\w\target\release\finaltools.exe", r"C:\w\target\finaltools.exe", r"C:\w\target\a\b\c\finaltools.exe"] {
            assert_eq!(may_power(Path::new(exe), &tagged, false), Err(Refusal::CacheFolder), "{exe}");
        }
        assert_eq!(may_power(Path::new(r"C:\w\finaltools.exe"), &tagged, false), Ok(()), "beside the tagged folder, not in it");
        assert_eq!(may_power(Path::new(r"C:\finaltools.exe"), disk(&[r"C:\CACHEDIR.TAG"]), false), Err(Refusal::CacheFolder), "the root");
    }

    #[test]
    fn cargo_variables_close_it() {
        assert_eq!(may_power(Path::new(r"C:\Program Files\FinalTools\finaltools.exe"), disk(&[]), true), Err(Refusal::CargoVariables));
    }

    #[test]
    fn an_installed_program_passes() {
        assert_eq!(may_power(Path::new(r"C:\Program Files\FinalTools\finaltools.exe"), disk(&[]), false), Ok(()));
        let one_of_them = disk(&[r"D:\tools\ft\deps", r"D:\tools\deps", r"D:\tools\ft\build"]);
        assert_eq!(may_power(Path::new(r"D:\tools\ft\finaltools.exe"), one_of_them, false), Ok(()), "a folder named deps alone is not cargo's");
        let higher = disk(&[r"D:\w\target\release\.fingerprint", r"D:\w\target\release\deps"]);
        assert_eq!(may_power(Path::new(r"D:\w\target\release\copies\mine\finaltools.exe"), higher, false), Ok(()), "two folders below a profile folder");
    }

    #[test]
    fn a_relative_path_closes_it() {
        for exe in ["finaltools.exe", r"target\release\finaltools.exe", r"\finaltools.exe"] {
            assert_eq!(may_power(Path::new(exe), disk(&[]), false), Err(Refusal::Relative), "{exe}");
        }
    }

    #[test]
    fn every_refusal_has_its_own_reason() {
        let all = [Refusal::Unresolved, Refusal::Relative, Refusal::CargoVariables, Refusal::CacheFolder, Refusal::BuildFolder];
        let reasons: HashSet<&str> = all.iter().map(|r| r.reason()).collect();
        assert_eq!(reasons.len(), all.len());
        assert!(reasons.iter().all(|r| !r.contains(':') && !r.contains('\\')), "no path in a reason");
    }

    /// The power calls are named in `src/power.rs` only, and the feature that declares most of them in the root
    /// manifest only; nothing includes `power.rs` by path. Only this repository's sources are read. The names are
    /// built by concatenation, so this file does not match itself.
    #[test]
    fn only_power_rs_names_a_power_api() {
        let apis = [
            ["Lock", "WorkStation"].concat(),
            ["Exit", "WindowsEx"].concat(),
            ["Set", "SuspendState"].concat(),
            ["Initiate", "SystemShutdown"].concat(),
            ["Initiate", "Shutdown"].concat(),
        ];
        let feature = ["Win32_System_", "Shutdown"].concat();
        let include = ["power", ".rs"].concat();
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let power = root.join("src").join(&include);
        let manifest = root.join("Cargo.toml");
        let mut files = vec![manifest.clone(), root.join("build.rs")];
        for dir in ["crates", "src", "tests"] {
            collect(&root.join(dir), &mut files);
        }
        assert!(files.len() > 50, "the sources are found: {}", files.len());
        let mut found = Vec::new();
        for f in &files {
            let text = std::fs::read_to_string(f).unwrap_or_else(|e| panic!("{}: {e}", f.display()));
            for api in &apis {
                if text.contains(api.as_str()) && *f != power {
                    found.push(format!("{}: {api}", f.display()));
                }
            }
            if text.contains(feature.as_str()) && *f != manifest {
                found.push(format!("{}: {feature}", f.display()));
            }
            if text.lines().any(|l| l.contains("#[path") && l.contains(include.as_str())) {
                found.push(format!("{}: includes {include}", f.display()));
            }
        }
        assert!(found.is_empty(), "{found:#?}");
        // The search finds what it looks for: the one file that may name them does.
        let own = std::fs::read_to_string(&power).expect("src/power.rs");
        for api in &apis[..3] {
            assert!(own.contains(api.as_str()), "{api}");
        }
        assert!(std::fs::read_to_string(&manifest).expect("Cargo.toml").contains(feature.as_str()));
    }

    /// Every `.rs` file and `Cargo.toml` under `dir`, skipping build output.
    fn collect(dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir() {
                if p.file_name().is_some_and(|n| n != "target") {
                    collect(&p, out);
                }
            } else if p.extension().is_some_and(|x| x == "rs") || p.file_name().is_some_and(|n| n == "Cargo.toml") {
                out.push(p);
            }
        }
    }
}
