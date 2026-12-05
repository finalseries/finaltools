//! The private window station and desktop of the headless tests (plan 4.1 "Isolation", spike S9).
//!
//! Each test that touches a clipboard runs in a child process of the test binary. The child creates an unnamed
//! window station (a named one is refused to a standard user), makes it the process's station, creates a desktop
//! in it and sets that desktop for each of its threads before the thread makes any window. Every clipboard call
//! of the child therefore reaches the private station's clipboard, never the operator's. Helper processes do not
//! inherit the station: they open it and its desktop by name and join them the same way.
//!
//! The parent never opens a clipboard. It reads the operator's clipboard sequence number before and after each
//! child, and fails the test when the number changed.

use std::path::Path;
use std::sync::OnceLock;

use windows::core::{HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, GENERIC_ALL, HANDLE, WAIT_TIMEOUT};
use windows::Win32::System::DataExchange::GetClipboardSequenceNumber;
use windows::Win32::System::StationsAndDesktops::{
    CreateDesktopW, CreateWindowStationW, GetProcessWindowStation, GetThreadDesktop, GetUserObjectInformationW, OpenDesktopW,
    OpenWindowStationW, SetProcessWindowStation, SetThreadDesktop, DESKTOP_CONTROL_FLAGS, HDESK, UOI_NAME,
};
use windows::Win32::System::Threading::{
    CreateProcessW, GetCurrentThreadId, TerminateProcess, WaitForSingleObject, CREATE_NO_WINDOW, PROCESS_INFORMATION, STARTUPINFOW,
};

/// `WINSTA_ALL_ACCESS`.
const WINSTA_ALL_ACCESS: u32 = 0x37F;

/// The station and desktop this process joined.
pub struct Station {
    pub winsta_name: String,
    pub desk_name: String,
    desk: isize,
}

static STATION: OnceLock<Station> = OnceLock::new();

fn object_name(h: HANDLE) -> Option<String> {
    let mut buf = [0u16; 256];
    let mut needed = 0u32;
    // SAFETY: the buffer and its size in bytes are given together.
    unsafe {
        GetUserObjectInformationW(h, UOI_NAME, Some(buf.as_mut_ptr().cast()), (buf.len() * 2) as u32, Some(&mut needed)).ok()?;
    }
    let end = buf.iter().position(|&u| u == 0).unwrap_or(buf.len());
    Some(String::from_utf16_lossy(&buf[..end]))
}

/// The operator's clipboard sequence number, read in the parent, which never joins a private station.
pub fn operator_sequence() -> u32 {
    assert!(STATION.get().is_none(), "the operator's number is read only by a process outside the private station");
    // SAFETY: a plain query.
    unsafe { GetClipboardSequenceNumber() }
}

/// Creates the private station and desktop and joins them on the calling thread. Once per process; later calls
/// join the calling thread to the same desktop. Panics when any step fails, before anything could reach a
/// clipboard.
pub fn enter() -> &'static Station {
    let st = STATION.get_or_init(|| {
        // SAFETY: plain object creation; the handles stay open for the life of the process.
        unsafe {
            let ws = CreateWindowStationW(PCWSTR::null(), 0, WINSTA_ALL_ACCESS, None).expect("an unnamed window station");
            SetProcessWindowStation(ws).expect("the private station set for the process");
            let desk = CreateDesktopW(&HSTRING::from("ft-h"), PCWSTR::null(), None, DESKTOP_CONTROL_FLAGS(0), GENERIC_ALL.0, None)
                .expect("a desktop in the private station");
            let winsta_name = object_name(HANDLE(ws.0)).expect("the station's name");
            let desk_name = object_name(HANDLE(desk.0)).expect("the desktop's name");
            assert!(!winsta_name.eq_ignore_ascii_case("WinSta0"), "the private station is not the interactive one");
            Station { winsta_name, desk_name, desk: desk.0 as isize }
        }
    });
    assert!(join_thread(), "the test thread joined the private desktop");
    st
}

/// Joins the calling thread to the private desktop and checks the station and desktop it is now on.
pub fn join_thread() -> bool {
    let Some(st) = STATION.get() else { return false };
    // SAFETY: the desktop handle stays open for the life of the process; the thread has no window yet.
    unsafe {
        let _ = SetThreadDesktop(HDESK(st.desk as *mut _));
    }
    on_private()
}

/// Whether the calling thread is on the private desktop of the private station.
pub fn on_private() -> bool {
    let Some(st) = STATION.get() else { return false };
    // SAFETY: plain queries of the calling process and thread.
    unsafe {
        let ws = GetProcessWindowStation().ok().and_then(|w| object_name(HANDLE(w.0)));
        let desk = GetThreadDesktop(GetCurrentThreadId()).ok().and_then(|d| object_name(HANDLE(d.0)));
        ws.as_deref() == Some(st.winsta_name.as_str()) && desk.as_deref() == Some(st.desk_name.as_str())
    }
}

/// A helper process joins the station and desktop its parent named, on the calling thread.
pub fn join_named(winsta: &str, desk: &str) {
    // SAFETY: plain opens; the handles stay open for the life of the helper.
    unsafe {
        let ws = OpenWindowStationW(&HSTRING::from(winsta), false, WINSTA_ALL_ACCESS).expect("open the parent's station");
        SetProcessWindowStation(ws).expect("join the parent's station");
        let d = OpenDesktopW(&HSTRING::from(desk), DESKTOP_CONTROL_FLAGS(0), false, GENERIC_ALL.0).expect("open the parent's desktop");
        SetThreadDesktop(d).expect("join the parent's desktop");
        let st = Station { winsta_name: winsta.to_string(), desk_name: desk.to_string(), desk: d.0 as isize };
        let _ = STATION.set(st);
    }
    assert!(on_private(), "the helper is on its parent's private desktop");
}

pub fn station() -> &'static Station {
    STATION.get().expect("the private station")
}

/// A program the test starts on the private station and desktop and ends when dropped. It cannot join by
/// itself, so the station and desktop are named in its start-up information (`lpDesktop`), the explicit way
/// to place a process the test does not build.
pub struct Started(PROCESS_INFORMATION);

impl Started {
    /// Starts `exe` with `args` and no window; fails when it is not running a moment later.
    pub fn new(exe: &Path, args: &str) -> Started {
        let st = station();
        let mut desktop: Vec<u16> = format!("{}\\{}", st.winsta_name, st.desk_name).encode_utf16().chain([0]).collect();
        let mut line: Vec<u16> = format!("\"{}\" {args}", exe.display()).encode_utf16().chain([0]).collect();
        let si = STARTUPINFOW { cb: size_of::<STARTUPINFOW>() as u32, lpDesktop: PWSTR(desktop.as_mut_ptr()), ..Default::default() };
        let mut pi = PROCESS_INFORMATION::default();
        // SAFETY: every buffer outlives the call; the handles returned are closed by `Drop`.
        unsafe {
            CreateProcessW(&HSTRING::from(exe.as_os_str()), Some(PWSTR(line.as_mut_ptr())), None, None, false, CREATE_NO_WINDOW, None, PCWSTR::null(), &si, &mut pi)
                .expect("start the program on the private desktop");
            assert_eq!(WaitForSingleObject(pi.hProcess, 300), WAIT_TIMEOUT, "the program runs on the private desktop");
        }
        Started(pi)
    }

    pub fn id(&self) -> u32 {
        self.0.dwProcessId
    }
}

impl Drop for Started {
    fn drop(&mut self) {
        // SAFETY: the handles of the process this test started, ended and closed once.
        unsafe {
            let _ = TerminateProcess(self.0.hProcess, 0);
            let _ = WaitForSingleObject(self.0.hProcess, 5_000);
            let _ = CloseHandle(self.0.hThread);
            let _ = CloseHandle(self.0.hProcess);
        }
    }
}
