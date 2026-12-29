//! Asking `remora serve` to quit from outside (#180): Ctrl+C, SIGTERM or SIGHUP on macOS
//! and Linux, Ctrl+C, Ctrl+Break or its console closing on Windows. The first ask quits
//! as closing the window does: no terminal starts any more, the list is saved, and the
//! programs are asked to end before what still runs is ended. A second Ctrl+C ends
//! remora at once.
//!
//! On Windows the console closing (and logging off, shutting down) is not like Ctrl+C:
//! Windows ends the process as soon as the handler returns, and about 5 s later at the
//! latest. So the handler holds that event until remora has ended its programs
//! (`ended`), and remora gives them less time then (`CLOSE_END_WAIT`).

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::Duration;

/// How often quitting was asked for.
static ASKED: AtomicU32 = AtomicU32::new(0);
/// Whether it was the console closing: Windows ends remora soon after.
static CLOSING: AtomicBool = AtomicBool::new(false);
/// Set once remora has ended its programs: a held console close may let go.
static ENDED: (Mutex<bool>, Condvar) = (Mutex::new(false), Condvar::new());

/// How long the programs get to end when the console closes: below what Windows gives
/// remora itself, so that what does not end is still ended, with all it started.
pub const CLOSE_END_WAIT: Duration = Duration::from_secs(3);

/// How long a console close is held at most, waiting for remora: just under Windows' 5 s.
#[cfg(windows)]
const CLOSE_HOLD: Duration = Duration::from_millis(4500);

const _: () = assert!(CLOSE_END_WAIT.as_millis() + 1000 < 4500);

/// How quitting was asked for, once it was.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Asked {
    /// Ctrl+C or a termination signal: as long as the programs need, up to `END_WAIT`.
    Interrupt,
    /// The console closes: Windows ends remora soon (`CLOSE_END_WAIT`).
    Closing,
}

/// Starts hearing them. Once only; an error when the system refuses.
pub fn listen() -> Result<(), String> {
    #[cfg(unix)]
    {
        ctrlc::set_handler(heard).map_err(|e| format!("cannot hear Ctrl+C: {e}"))
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Console::SetConsoleCtrlHandler;
        // Ignoring Ctrl+C is inherited from whatever started remora: heard again here.
        // SAFETY: plain calls; the handler is a function that lives as long as the program.
        unsafe { SetConsoleCtrlHandler(None, 0) };
        match unsafe { SetConsoleCtrlHandler(Some(on_console), 1) } {
            0 => Err(format!(
                "cannot hear Ctrl+C: {}",
                std::io::Error::last_os_error()
            )),
            _ => Ok(()),
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        Ok(())
    }
}

/// Whether quitting was asked for, and how.
pub fn asked() -> Option<Asked> {
    match ASKED.load(Ordering::SeqCst) {
        0 => None,
        _ if CLOSING.load(Ordering::SeqCst) => Some(Asked::Closing),
        _ => Some(Asked::Interrupt),
    }
}

/// remora has ended its programs: a console close that waits for it may let go.
pub fn ended() {
    *ENDED.0.lock().unwrap() = true;
    ENDED.1.notify_all();
}

/// One more ask. The second ends remora at once: the user does not want to wait.
fn heard() {
    if ASKED.fetch_add(1, Ordering::SeqCst) >= 1 {
        std::process::exit(130);
    }
}

/// Windows' console handler, on a thread Windows starts for it.
#[cfg(windows)]
unsafe extern "system" fn on_console(kind: u32) -> windows_sys::core::BOOL {
    use windows_sys::Win32::System::Console::{
        CTRL_BREAK_EVENT, CTRL_CLOSE_EVENT, CTRL_C_EVENT, CTRL_LOGOFF_EVENT, CTRL_SHUTDOWN_EVENT,
    };
    match kind {
        CTRL_C_EVENT | CTRL_BREAK_EVENT => {
            heard();
            1
        }
        CTRL_CLOSE_EVENT | CTRL_LOGOFF_EVENT | CTRL_SHUTDOWN_EVENT => {
            CLOSING.store(true, Ordering::SeqCst);
            ASKED.fetch_add(1, Ordering::SeqCst);
            // Windows ends remora when this returns: not before its programs are ended.
            let done = ENDED.0.lock().unwrap();
            let _ = ENDED
                .1
                .wait_timeout_while(done, CLOSE_HOLD, |ended| !*ended);
            1
        }
        _ => 0,
    }
}
