//! The source application of a copy (REQ-202, plan 1.4): the process of the window in the foreground when the
//! update was handled, named by the file description of its executable, else by the executable's file name.
//! Looked up on the engine thread, after the clipboard is closed, and only for a copy that was admitted.

use std::collections::HashMap;
use std::path::Path;

use windows::core::{HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};
use windows::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION};

/// The name FinalTools' own copies show (REQ-209).
pub(crate) const FINALTOOLS: &str = "FinalTools";

/// Names already read, by executable path.
#[derive(Default)]
pub(crate) struct Names(HashMap<String, String>);

impl Names {
    /// The display name of process `pid`; `None` when it cannot be read (shown as 未知来源).
    pub(crate) fn of(&mut self, pid: u32) -> Option<String> {
        let exe = image_path(pid)?;
        if let Some(n) = self.0.get(&exe) {
            return Some(n.clone());
        }
        let name = description(&exe).or_else(|| Path::new(&exe).file_name().map(|f| f.to_string_lossy().into_owned()))?;
        self.0.insert(exe, name.clone());
        Some(name)
    }
}

/// The full path of a process's executable.
pub(crate) fn image_path(pid: u32) -> Option<String> {
    // SAFETY: a process handle opened for a limited query and closed before returning; the buffer and its
    // length are given together.
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = vec![0u16; 32_768];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len).is_ok();
        let _ = CloseHandle(h);
        ok.then(|| String::from_utf16_lossy(&buf[..len as usize]))
    }
}

/// The `FileDescription` of an executable's version resource, in the first language it lists.
pub(crate) fn description(exe: &str) -> Option<String> {
    let path = HSTRING::from(exe);
    // SAFETY: the version block is read into a buffer of the size the system gave, and every pointer
    // `VerQueryValueW` returns points into that buffer, which outlives its use here.
    unsafe {
        let size = GetFileVersionInfoSizeW(&path, None);
        if size == 0 {
            return None;
        }
        let mut block = vec![0u8; size as usize];
        GetFileVersionInfoW(&path, None, size, block.as_mut_ptr().cast()).ok()?;
        let mut p: *mut core::ffi::c_void = std::ptr::null_mut();
        let mut len = 0u32;
        let translation = HSTRING::from(r"\VarFileInfo\Translation");
        if !VerQueryValueW(block.as_ptr().cast(), PCWSTR(translation.as_ptr()), &mut p, &mut len).as_bool() || len < 4 {
            return None;
        }
        let pair = std::slice::from_raw_parts(p as *const u16, 2);
        let key = HSTRING::from(format!(r"\StringFileInfo\{:04x}{:04x}\FileDescription", pair[0], pair[1]));
        if !VerQueryValueW(block.as_ptr().cast(), PCWSTR(key.as_ptr()), &mut p, &mut len).as_bool() || len == 0 {
            return None;
        }
        let units = std::slice::from_raw_parts(p as *const u16, len as usize);
        let end = units.iter().position(|&u| u == 0).unwrap_or(units.len());
        let s = String::from_utf16_lossy(&units[..end]).trim().to_string();
        (!s.is_empty()).then_some(s)
    }
}
