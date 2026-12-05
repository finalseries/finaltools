//! Every test that touches a clipboard runs its body in a child process of the test binary, in a private window
//! station (see `station`). The parent reads the operator's clipboard sequence number before and after the
//! child and fails when it moved.
//!
//! An unnamed station is named after the logon session, so every child of every test binary of this session
//! joins the same one and shares its clipboard. Children therefore run one at a time: the parent takes a named
//! mutex of the session before it starts a child and releases it after the child ended.

use std::io::Read;
use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use windows::core::w;
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject, INFINITE};

use super::station;

/// The turn of one child on the shared private station.
struct Turn(HANDLE);

impl Turn {
    fn take() -> Turn {
        // SAFETY: a named mutex of this logon session, waited for, released and closed by `Drop` on this thread.
        unsafe {
            let h = CreateMutexW(None, false, w!("Local\\FinalTools-clip-h-station")).expect("the station's mutex");
            // An abandoned mutex (a run that was killed) is owned all the same.
            let _ = WaitForSingleObject(h, INFINITE);
            Turn(h)
        }
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        // SAFETY: owned by this thread since `take`.
        unsafe {
            let _ = ReleaseMutex(self.0);
            let _ = CloseHandle(self.0);
        }
    }
}

/// The variable that tells a run of the test binary it is the child of one test.
pub const ENV_CHILD: &str = "FT_CLIP_H_CHILD";

/// No console window for a child, whatever the parent was started from.
pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// How long one child may run.
const CHILD_LIMIT: Duration = Duration::from_secs(300);

/// Runs `body` in a child process on a private station; in the child itself, runs it. `name` is the test's
/// name as the harness lists it.
pub fn isolated(name: &str, body: impl FnOnce()) {
    match std::env::var(ENV_CHILD) {
        Ok(n) if n == name => {
            station::enter();
            body();
        }
        // A child of another test: `--exact` keeps this from running there.
        Ok(_) => {}
        Err(_) => parent(name),
    }
}

/// The test binary runs again with only `name`, with `env` set, and the parent waits for it. Returns what it
/// printed; fails when it failed, ran no test, or ran past its limit.
pub fn run_child(name: &str, env: &[(&str, &str)]) -> String {
    let exe = std::env::current_exe().expect("the test binary");
    let mut cmd = Command::new(exe);
    cmd.args([name, "--exact", "--nocapture", "--test-threads=1"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW);
    for (k, v) in env {
        cmd.env(k, v);
    }
    let mut child = cmd.spawn().expect("start the child");
    let mut out = child.stdout.take().unwrap();
    let mut err = child.stderr.take().unwrap();
    let o = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = out.read_to_string(&mut s);
        s
    });
    let e = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = err.read_to_string(&mut s);
        s
    });
    let start = Instant::now();
    let status = loop {
        if let Some(s) = child.try_wait().expect("the child's state") {
            break Some(s);
        }
        if start.elapsed() > CHILD_LIMIT {
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    let text = format!("{}{}", o.join().unwrap_or_default(), e.join().unwrap_or_default());
    match status {
        None => panic!("{name}: the child ran past {CHILD_LIMIT:?}\n{text}"),
        Some(s) if !s.success() => panic!("{name}: the child failed ({s})\n{text}"),
        Some(_) => {
            assert!(text.contains("1 passed"), "{name}: the child ran no test\n{text}");
            text
        }
    }
}

fn parent(name: &str) {
    let _turn = Turn::take();
    let before = station::operator_sequence();
    let text = run_child(name, &[(ENV_CHILD, name)]);
    if std::env::var_os("FT_CLIP_H_SHOW").is_some() {
        println!("{text}");
    }
    let after = station::operator_sequence();
    assert_eq!(before, after, "{name}: the operator's clipboard sequence number moved during the test");
}

/// A test whose body runs in a private window station.
#[macro_export]
macro_rules! isolated {
    ($($(#[$m:meta])* fn $name:ident() $body:block)*) => {
        $(
            $(#[$m])*
            #[test]
            fn $name() {
                kit::child::isolated(stringify!($name), || $body)
            }
        )*
    };
}
