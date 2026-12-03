//! The data folder: settings and user data files. A file that does not parse is set aside under another
//! name, never deleted, and the program starts from defaults. Writes go through a temporary file and an
//! atomic replace, on a writer thread.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Sender};
use std::thread::JoinHandle;
use std::time::{SystemTime, UNIX_EPOCH};

use ft_launcher_core::persist::{
    decode_settings, decode_user_data, encode_settings, encode_user_data, LoadError, SETTINGS_FILE, USER_DATA_FILE,
};
use ft_launcher_core::settings::Settings;
use ft_launcher_core::user::UserData;
use windows::Win32::UI::Shell::{FOLDERID_LocalAppData, SHGetKnownFolderPath, KF_FLAG_DEFAULT};

use crate::util::{log, take_co_string};

/// `%LOCALAPPDATA%\FinalTools\launcher`.
pub fn default_data_dir() -> PathBuf {
    // SAFETY: the returned string is owned by us and freed by `take_co_string`.
    let base = unsafe { SHGetKnownFolderPath(&FOLDERID_LocalAppData, KF_FLAG_DEFAULT, None) }
        .map(|p| unsafe { take_co_string(p) })
        .unwrap_or_default();
    PathBuf::from(base).join("FinalTools").join("launcher")
}

pub struct Store {
    dir: PathBuf,
    writer: Option<Sender<(PathBuf, String)>>,
    thread: Option<JoinHandle<()>>,
}

impl Store {
    pub fn open(dir: &Path) -> io::Result<Store> {
        std::fs::create_dir_all(dir)?;
        let (tx, rx) = channel::<(PathBuf, String)>();
        let thread = std::thread::Builder::new().name("writer".into()).spawn(move || {
            while let Ok(first) = rx.recv() {
                // Only the newest contents of each file matter.
                let mut pending = vec![first];
                while let Ok(more) = rx.try_recv() {
                    pending.retain(|(p, _)| *p != more.0);
                    pending.push(more);
                }
                for (path, text) in pending {
                    if let Err(e) = write_replace(&path, &text) {
                        log(&format!("write {} failed: {e}", path.display()));
                    }
                }
            }
        })?;
        Ok(Store { dir: dir.to_path_buf(), writer: Some(tx), thread: Some(thread) })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn load_settings(&self) -> Settings {
        load(&self.dir.join(SETTINGS_FILE), decode_settings)
    }

    pub fn load_user_data(&self) -> UserData {
        load(&self.dir.join(USER_DATA_FILE), decode_user_data)
    }

    pub fn save_settings(&self, s: &Settings) {
        self.write(SETTINGS_FILE, encode_settings(s));
    }

    pub fn save_user_data(&self, u: &UserData) {
        self.write(USER_DATA_FILE, encode_user_data(u));
    }

    fn write(&self, name: &str, text: String) {
        if let Some(tx) = &self.writer {
            let _ = tx.send((self.dir.join(name), text));
        }
    }
}

impl Drop for Store {
    /// Finishes every pending write.
    fn drop(&mut self) {
        self.writer = None;
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn write_replace(path: &Path, text: &str) -> io::Result<()> {
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)
}

fn load<T: Default>(path: &Path, decode: fn(&str) -> Result<T, LoadError>) -> T {
    let text = match std::fs::read(path) {
        Ok(bytes) => String::from_utf8(bytes).map_err(|_| LoadError::Unreadable),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return T::default(),
        Err(e) => {
            log(&format!("read {} failed: {e}; starting from defaults", path.display()));
            return T::default();
        }
    };
    match text.and_then(|t| decode(&t)) {
        Ok(v) => v,
        Err(why) => {
            let aside = set_aside(path);
            log(&format!("{} could not be used ({why:?}); kept as {}; starting from defaults", path.display(), aside.display()));
            T::default()
        }
    }
}

/// Renames `path` to `<name>.unreadable-<seconds>[-n]` and returns the new path.
pub fn set_aside(path: &Path) -> PathBuf {
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let mut n = 0;
    loop {
        let suffix = if n == 0 { format!("{name}.unreadable-{secs}") } else { format!("{name}.unreadable-{secs}-{n}") };
        let target = path.with_file_name(suffix);
        if !target.exists() {
            return match std::fs::rename(path, &target) {
                Ok(()) => target,
                Err(_) => path.to_path_buf(),
            };
        }
        n += 1;
    }
}
