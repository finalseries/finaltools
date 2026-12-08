//! Lock, sleep, sign out, restart and shut down (03's REQ-312 to REQ-314). The only file of the workspace that names
//! these calls. `main.rs` declares it for a normal build of the program only: `cfg(test)` and the `desktop-tests`
//! feature leave it out, so no test build contains the calls. Before any call, [`crate::gate`] refuses in a copy
//! that cargo built in place or started. Nothing here forces: an application that holds the session keeps it
//! (REQ-314), and nothing asks for elevation.

use ft_launcher_core::session::{ActionOutcome, Failure, Power};
use ft_launcher_win::util::log;
use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_NOT_ALL_ASSIGNED, HANDLE, LUID};
use windows::Win32::Security::{
    AdjustTokenPrivileges, LookupPrivilegeValueW, LUID_AND_ATTRIBUTES, SE_PRIVILEGE_ENABLED, SE_SHUTDOWN_NAME,
    TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_PRIVILEGES_ATTRIBUTES, TOKEN_QUERY,
};
use windows::Win32::System::Power::{IsPwrSuspendAllowed, SetSuspendState};
use windows::Win32::System::Shutdown::{
    ExitWindowsEx, LockWorkStation, EWX_HYBRID_SHUTDOWN, EWX_LOGOFF, EWX_REBOOT, EWX_SHUTDOWN, EXIT_WINDOWS_FLAGS,
    SHTDN_REASON_FLAG_PLANNED, SHTDN_REASON_MAJOR_OTHER, SHTDN_REASON_MINOR_OTHER,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

/// Runs one power action, on an action thread. The log line names the action and the outcome only.
pub(crate) fn run(p: Power) -> ActionOutcome {
    let id = id(p);
    if let Err(r) = crate::gate::this_process() {
        log(&format!("power: {id}: refused, a development build ({})", r.reason()));
        return ActionOutcome::Failed(Failure::DevelopmentBuild);
    }
    let outcome = match p {
        Power::Lock => lock(),
        Power::Sleep => sleep(),
        Power::SignOut => exit(EWX_LOGOFF),
        Power::Restart => with_shutdown_privilege(|| exit(EWX_REBOOT)),
        // As the Start menu does: "Beginning with Windows 8: You can prepare the system for a faster startup by
        // combining the EWX_HYBRID_SHUTDOWN flag with the EWX_SHUTDOWN flag." (ExitWindowsEx)
        Power::ShutDown => with_shutdown_privilege(|| exit(EWX_SHUTDOWN | EWX_HYBRID_SHUTDOWN)),
    };
    log(&format!("power: {id}: {outcome:?}"));
    outcome
}

fn id(p: Power) -> &'static str {
    match p {
        Power::Lock => "lock",
        Power::Sleep => "sleep",
        Power::SignOut => "sign-out",
        Power::Restart => "restart",
        Power::ShutDown => "shut-down",
    }
}

fn lock() -> ActionOutcome {
    // SAFETY: no arguments; it only starts the lock.
    match unsafe { LockWorkStation() } {
        Ok(()) => ActionOutcome::Done,
        Err(_) => ActionOutcome::Failed(Failure::Refused),
    }
}

/// Sleep, never hibernate: a machine that cannot sleep gets a notice, and the hibernate argument is always false.
fn sleep() -> ActionOutcome {
    // SAFETY: a plain query.
    if unsafe { IsPwrSuspendAllowed() } == 0 {
        return ActionOutcome::Failed(Failure::Unsupported);
    }
    with_shutdown_privilege(|| {
        // SAFETY: suspend (bHibernate false), not forced, wake events left on. It returns after the machine wakes.
        if unsafe { SetSuspendState(0, 0, 0) } != 0 {
            ActionOutcome::Done
        } else {
            ActionOutcome::Failed(Failure::Refused)
        }
    })
}

/// Starts ending the session. Never with `EWX_FORCE` or `EWX_FORCEIFHUNG`: an application may hold it (REQ-314).
/// Windows ends it after this returns, so `Done` means it started, and a session another program or Windows's own
/// prompt keeps is still `Done`.
fn exit(flags: EXIT_WINDOWS_FLAGS) -> ActionOutcome {
    let reason = SHTDN_REASON_MAJOR_OTHER | SHTDN_REASON_MINOR_OTHER | SHTDN_REASON_FLAG_PLANNED;
    // SAFETY: flags and a reason; no memory is handed over.
    match unsafe { ExitWindowsEx(flags, reason) } {
        Ok(()) => ActionOutcome::Done,
        Err(_) => ActionOutcome::Failed(Failure::Refused),
    }
}

/// Runs `f` with the shutdown privilege enabled, then puts the privilege back as it was. The privilege must already
/// be in the process's token: nothing is elevated, and without it the action is refused.
/// The token is the whole process's: one action thread at a time enables, uses and puts back the privilege, so one
/// that finishes never takes it from another still using it.
fn with_shutdown_privilege(f: impl FnOnce() -> ActionOutcome) -> ActionOutcome {
    static PRIVILEGE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    // A thread that panicked while holding it left the privilege as it was; the section is still one at a time.
    let _one_at_a_time = PRIVILEGE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut token = HANDLE::default();
    // SAFETY: this process's own token, written to a local handle closed below.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY, &mut token) }.is_err() {
        return ActionOutcome::Failed(Failure::Refused);
    }
    let outcome = match enable(token) {
        Some(previous) => {
            let outcome = f();
            // SAFETY: the state the enabling returned, on the same token.
            unsafe {
                let _ = AdjustTokenPrivileges(token, false, Some(&previous as *const _), 0, None, None);
            }
            outcome
        }
        None => ActionOutcome::Failed(Failure::Refused),
    };
    // SAFETY: the handle opened above.
    unsafe {
        let _ = CloseHandle(token);
    }
    outcome
}

/// Enables the shutdown privilege; the earlier state to put back, or `None` when the token does not hold it.
fn enable(token: HANDLE) -> Option<TOKEN_PRIVILEGES> {
    let mut luid = LUID::default();
    // SAFETY: a constant name and a local out value.
    unsafe { LookupPrivilegeValueW(None, SE_SHUTDOWN_NAME, &mut luid) }.ok()?;
    let new = TOKEN_PRIVILEGES { PrivilegeCount: 1, Privileges: [LUID_AND_ATTRIBUTES { Luid: luid, Attributes: SE_PRIVILEGE_ENABLED }] };
    let mut previous =
        TOKEN_PRIVILEGES { PrivilegeCount: 0, Privileges: [LUID_AND_ATTRIBUTES { Luid: LUID::default(), Attributes: TOKEN_PRIVILEGES_ATTRIBUTES(0) }] };
    let mut length = 0u32;
    let size = std::mem::size_of::<TOKEN_PRIVILEGES>() as u32;
    // SAFETY: local structures sized as declared.
    unsafe { AdjustTokenPrivileges(token, false, Some(&new as *const _), size, Some(&mut previous as *mut _), Some(&mut length as *mut _)) }.ok()?;
    // It succeeds without enabling anything when the token lacks the privilege; only the last error tells.
    // SAFETY: a plain query, right after the call it reports on.
    if unsafe { GetLastError() } == ERROR_NOT_ALL_ASSIGNED {
        return None;
    }
    Some(previous)
}
