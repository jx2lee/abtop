//! Stopping an agent (`x`) without leaving its terminal broken.
//!
//! Agent TUIs turn on the alternate screen, mouse reporting and extended keys.
//! SIGKILL gives them no chance to turn these off, so the shell that gets the
//! terminal back prints trackpad scrolls as `^[[<65;…M`. Claude Code restores
//! the terminal on SIGTERM, but Codex does not, so the modes are also reset
//! from outside once the process is gone.

use std::io::Write;
use std::process::Command;
use std::time::{Duration, Instant};

/// How long an agent gets to exit on SIGTERM before SIGKILL. Claude Code runs
/// its SessionEnd hooks during this time.
const GRACE: Duration = Duration::from_secs(5);
const KILL_WAIT: Duration = Duration::from_secs(1);
const POLL: Duration = Duration::from_millis(100);

/// Turns off what agent TUIs enable: mouse reporting, focus events,
/// modifyOtherKeys, kitty keyboard flags (kept per screen, so popped on both),
/// the alternate screen and a hidden cursor. Each one is a no-op when the mode
/// is already off. `?1047l` leaves the alternate screen without the cursor
/// restore of `?1049l`, so after a clean exit the shell prompt stays put.
/// Bracketed paste is left alone because the shell uses it.
const TERMINAL_RESET: &[u8] = b"\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1005l\x1b[?1006l\x1b[?1015l\
\x1b[?1004l\x1b[>4m\x1b[<u\x1b[?1047l\x1b[<u\x1b[?25h";

/// Send SIGTERM to `pid` and return. A background thread sends SIGKILL after
/// [`GRACE`] if the process is still `is_agent` (guards against PID reuse),
/// then resets the modes of its terminal once it has exited.
pub fn stop_agent(pid: u32, is_agent: fn(u32) -> bool) {
    #[cfg(unix)]
    let tty = crate::jump::pid_tty(pid);
    #[cfg(not(unix))]
    let tty: Option<String> = None;

    signal(pid, "TERM");
    std::thread::spawn(move || {
        let exited = wait_for_exit(pid, GRACE)
            || (is_agent(pid) && {
                signal(pid, "KILL");
                wait_for_exit(pid, KILL_WAIT)
            });
        if let (true, Some(tty)) = (exited, tty) {
            reset_terminal(&tty);
        }
    });
}

fn signal(pid: u32, sig: &str) {
    let _ = Command::new("kill")
        .args([&format!("-{sig}"), &pid.to_string()])
        .output();
}

/// Poll until `pid` is gone or a zombie, up to `timeout`.
fn wait_for_exit(pid: u32, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if !is_running(pid) {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(POLL);
    }
}

fn is_running(pid: u32) -> bool {
    Command::new("ps")
        .args(["-o", "stat=", "-p", &pid.to_string()])
        .output()
        .map(|out| state_is_running(&String::from_utf8_lossy(&out.stdout)))
        .unwrap_or(false)
}

/// `ps -o stat=` prints nothing for a gone PID and `Z…` for a zombie.
fn state_is_running(stat: &str) -> bool {
    let stat = stat.trim();
    !stat.is_empty() && !stat.starts_with('Z')
}

fn reset_terminal(tty: &str) {
    if let Ok(mut f) = std::fs::OpenOptions::new().write(true).open(tty) {
        let _ = f.write_all(TERMINAL_RESET);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gone_or_zombie_is_not_running() {
        assert!(state_is_running("S+\n"));
        assert!(state_is_running(" R "));
        assert!(!state_is_running(""));
        assert!(!state_is_running("Z+\n"));
    }

    #[test]
    fn reset_never_touches_bracketed_paste_or_restores_the_cursor() {
        let reset = String::from_utf8_lossy(TERMINAL_RESET);
        assert!(!reset.contains("2004"));
        assert!(!reset.contains("1049"));
        assert!(reset.contains("\x1b[?1003l") && reset.contains("\x1b[?1006l"));
    }

    #[cfg(unix)]
    #[test]
    fn sigterm_stops_a_process_that_exits_on_it() {
        let mut child = Command::new("sleep").arg("30").spawn().unwrap();
        let pid = child.id();
        stop_agent(pid, |_| false);
        let started = Instant::now();
        let _ = child.wait();
        assert!(started.elapsed() < GRACE);
    }
}
