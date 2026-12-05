//! The store's files and the one place they are changed. Every change is a durable step: it is written, then
//! flushed to the disk, and only then is the next one begun (plan 1.3). The steps are the core's
//! [`Step`]s, plus writing a new log under a temporary name and renaming it into place.

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read};
use std::os::windows::fs::FileExt;
use std::path::{Path, PathBuf};

use ft_clip_core::store::blob::Listed;
use ft_clip_core::store::ledger::Step;

use crate::store::{Fault, Options, Probe};
use crate::sys;

pub(crate) const LOG: &str = "history.log";
pub(crate) const LOG_TEMP: &str = "history.log.tmp";
pub(crate) const BLOBS: &str = "blobs";

/// The bytes a zeroing writes at a time.
const ZERO_CHUNK: usize = 64 * 1024;

/// The names a durable step reports to a [`Probe`].
pub mod label {
    pub const WRITE: &str = "write";
    pub const RENAME: &str = "rename";
    pub const APPEND: &str = "append";
    pub const ZERO: &str = "zero";
    pub const OVERWRITE: &str = "overwrite";
    pub const DELETE: &str = "delete";
    pub const CUT: &str = "cut";
    /// A new log written under its temporary name: a new store, or a compaction.
    pub const LOG_WRITE: &str = "log-write";
    /// That log renamed over `history.log`.
    pub const LOG_RENAME: &str = "log-rename";
}

pub(crate) struct Disk {
    dir: PathBuf,
    blobs: PathBuf,
    log: Option<File>,
    log_len: u64,
    /// The length of every file of `blobs\` the store knows of.
    lens: BTreeMap<String, u64>,
    flush: bool,
    probe: Option<Box<dyn Probe>>,
}

impl Disk {
    pub(crate) fn new(dir: &Path, options: Options) -> Disk {
        Disk {
            dir: dir.to_path_buf(),
            blobs: dir.join(BLOBS),
            log: None,
            log_len: 0,
            lens: BTreeMap::new(),
            flush: options.flush,
            probe: options.probe,
        }
    }

    pub(crate) fn log_path(&self) -> PathBuf {
        self.dir.join(LOG)
    }

    pub(crate) fn log_len(&self) -> u64 {
        self.log_len
    }

    pub(crate) fn has_log(&self) -> bool {
        self.log.is_some()
    }

    /// Creates the folders; an error is left for the first write to meet.
    pub(crate) fn make_dirs(&self) {
        let _ = fs::create_dir_all(&self.blobs);
    }

    /// The whole log, read from its file, and the file kept open for the store's writes.
    pub(crate) fn open_log(&mut self) -> io::Result<Vec<u8>> {
        let mut f = OpenOptions::new().read(true).write(true).open(self.log_path())?;
        let mut bytes = Vec::new();
        f.read_to_end(&mut bytes)?;
        self.log_len = bytes.len() as u64;
        self.log = Some(f);
        Ok(bytes)
    }

    pub(crate) fn close_log(&mut self) {
        self.log = None;
        self.log_len = 0;
    }

    /// Removes a temporary log a crash left behind. It is never a log in use.
    pub(crate) fn remove_temp_log(&self) {
        let _ = fs::remove_file(self.dir.join(LOG_TEMP));
    }

    /// One listing of `blobs\`: the files, by name and length. Anything else in the folder is passed over.
    pub(crate) fn list_blobs(&mut self) -> Vec<Listed> {
        let mut out = Vec::new();
        if let Ok(rd) = fs::read_dir(&self.blobs) {
            for e in rd.flatten() {
                let Ok(meta) = e.metadata() else { continue };
                let Ok(name) = e.file_name().into_string() else { continue };
                if meta.is_file() {
                    out.push(Listed { name, len: meta.len() });
                }
            }
        }
        out.sort_by(|a, b| a.name.cmp(&b.name));
        self.lens = out.iter().map(|l| (l.name.clone(), l.len)).collect();
        out
    }

    /// The files of `blobs\` as the store knows them, for a compaction.
    pub(crate) fn listing(&self) -> Vec<Listed> {
        self.lens.iter().map(|(name, len)| Listed { name: name.clone(), len: *len }).collect()
    }

    /// The length of a file of `blobs\` as the store knows it; 0 when there is none.
    pub(crate) fn blob_len(&self, name: &str) -> u64 {
        self.lens.get(name).copied().unwrap_or(0)
    }

    pub(crate) fn blob_path(&self, name: &str) -> PathBuf {
        self.blobs.join(name)
    }

    /// `len` bytes of the log at `at`; fewer at its end.
    pub(crate) fn read_log(&self, at: u64, len: u64) -> io::Result<Vec<u8>> {
        let f = self.log.as_ref().ok_or_else(no_log)?;
        let end = at.saturating_add(len).min(self.log_len);
        let mut buf = vec![0u8; end.saturating_sub(at) as usize];
        let mut done = 0;
        while done < buf.len() {
            let n = f.seek_read(&mut buf[done..], at + done as u64)?;
            if n == 0 {
                buf.truncate(done);
                break;
            }
            done += n;
        }
        Ok(buf)
    }

    pub(crate) fn read_log_all(&self) -> io::Result<Vec<u8>> {
        self.read_log(0, self.log_len)
    }

    /// Runs one step and makes it durable.
    pub(crate) fn run(&mut self, step: &Step<'_>) -> io::Result<()> {
        match step {
            Step::Write { name, parts } => {
                let fault = self.fault(label::WRITE);
                let path = self.blobs.join(name);
                let mut f = File::create(&path)?;
                self.lens.insert(name.clone(), 0);
                let mut budget = fault.map(Fault::budget);
                let mut written = 0u64;
                for p in parts {
                    written += write_all_at(&f, p, written, &mut budget)? as u64;
                }
                self.lens.insert(name.clone(), written);
                if budget.is_some() {
                    return Err(injected());
                }
                self.sync(&mut f)?;
                self.durable(label::WRITE);
            }
            Step::Rename { from, to } => {
                self.refuse(label::RENAME)?;
                sys::rename_through(&self.blobs.join(from), &self.blobs.join(to))?;
                let len = self.lens.remove(from).unwrap_or(0);
                self.lens.insert(to.clone(), len);
                self.durable(label::RENAME);
            }
            Step::Append { at, bytes } => {
                let fault = self.fault(label::APPEND);
                if *at != self.log_len {
                    return Err(io::Error::other("append away from the end of the log"));
                }
                let f = self.log.as_ref().ok_or_else(no_log)?;
                let mut budget = fault.map(Fault::budget);
                let written = write_all_at(f, bytes, *at, &mut budget);
                if written.is_err() || budget.is_some() {
                    // What reached the file counts, so a failed append is cut back from the length it really has.
                    self.log_len = f.metadata().map_or(at + bytes.len() as u64, |m| m.len());
                    return Err(written.err().unwrap_or_else(injected));
                }
                self.log_len = at + bytes.len() as u64;
                self.sync_log()?;
                self.durable(label::APPEND);
            }
            Step::Zero { from, to } => {
                self.refuse(label::ZERO)?;
                let f = self.log.as_ref().ok_or_else(no_log)?;
                let zeros = vec![0u8; ZERO_CHUNK.min(to.saturating_sub(*from) as usize)];
                let mut at = *from;
                while at < *to {
                    let n = (*to - at).min(zeros.len() as u64) as usize;
                    write_all_at(f, &zeros[..n], at, &mut None)?;
                    at += n as u64;
                }
                self.sync_log()?;
                self.durable(label::ZERO);
            }
            Step::Overwrite { at, bytes } => {
                self.refuse(label::OVERWRITE)?;
                let f = self.log.as_ref().ok_or_else(no_log)?;
                write_all_at(f, bytes, *at, &mut None)?;
                self.sync_log()?;
                self.durable(label::OVERWRITE);
            }
            Step::Delete { name } => {
                self.refuse(label::DELETE)?;
                match fs::remove_file(self.blobs.join(name)) {
                    Ok(()) => {}
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                    Err(e) => return Err(e),
                }
                self.lens.remove(name);
                self.durable(label::DELETE);
            }
            Step::Cut { len } => {
                self.refuse(label::CUT)?;
                let f = self.log.as_ref().ok_or_else(no_log)?;
                f.set_len(*len)?;
                self.log_len = *len;
                self.sync_log()?;
                self.durable(label::CUT);
            }
        }
        Ok(())
    }

    /// Writes `bytes` as the new log: under a temporary name, flushed, then renamed over `history.log`, which is
    /// then opened for the store's writes. Two durable steps.
    pub(crate) fn replace_log(&mut self, bytes: &[u8]) -> io::Result<()> {
        let temp = self.dir.join(LOG_TEMP);
        let fault = self.fault(label::LOG_WRITE);
        let mut f = File::create(&temp)?;
        let mut budget = fault.map(Fault::budget);
        write_all_at(&f, bytes, 0, &mut budget)?;
        if budget.is_some() {
            drop(f);
            let _ = fs::remove_file(&temp);
            return Err(injected());
        }
        self.sync(&mut f)?;
        drop(f);
        self.durable(label::LOG_WRITE);
        self.refuse(label::LOG_RENAME)?;
        // The old log's handle is closed first: a file open without delete sharing cannot be replaced.
        self.close_log();
        sys::rename_through(&temp, &self.log_path())?;
        self.durable(label::LOG_RENAME);
        self.open_log().map(drop)
    }

    fn sync(&mut self, f: &mut File) -> io::Result<()> {
        if self.flush {
            f.sync_all()?;
            self.flushed();
        }
        Ok(())
    }

    fn sync_log(&mut self) -> io::Result<()> {
        if self.flush {
            self.log.as_ref().ok_or_else(no_log)?.sync_all()?;
            self.flushed();
        }
        Ok(())
    }

    fn flushed(&mut self) {
        if let Some(p) = self.probe.as_mut() {
            p.flushed();
        }
    }

    fn fault(&mut self, step: &'static str) -> Option<Fault> {
        self.probe.as_mut().and_then(|p| p.fault(step))
    }

    /// A step that writes no counted bytes: any fault fails it before it starts.
    fn refuse(&mut self, step: &'static str) -> io::Result<()> {
        match self.fault(step) {
            Some(_) => Err(injected()),
            None => Ok(()),
        }
    }

    fn durable(&mut self, step: &'static str) {
        if let Some(p) = self.probe.as_mut() {
            p.durable(step);
        }
    }
}

impl Fault {
    /// How many bytes the step may write before it fails.
    fn budget(self) -> usize {
        match self {
            Fault::Fail => 0,
            Fault::Partial(n) => n,
        }
    }
}

/// Writes `bytes` at `at`. With a budget set (an injected fault), only the first `budget` bytes are written and
/// the budget is spent down; bytes left over fail the write. Returns how many bytes reached the file.
fn write_all_at(f: &File, bytes: &[u8], at: u64, budget: &mut Option<usize>) -> io::Result<usize> {
    let take = match budget {
        Some(b) => {
            let n = (*b).min(bytes.len());
            *b -= n;
            n
        }
        None => bytes.len(),
    };
    let mut done = 0;
    while done < take {
        let n = f.seek_write(&bytes[done..take], at + done as u64)?;
        if n == 0 {
            return Err(io::Error::from(io::ErrorKind::WriteZero));
        }
        done += n;
    }
    if take < bytes.len() {
        return Err(injected());
    }
    Ok(done)
}

fn no_log() -> io::Error {
    io::Error::other("no log is open")
}

fn injected() -> io::Error {
    io::Error::other("injected fault")
}
