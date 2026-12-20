//! The `kill(pid, 0)` fallback of `process_matches`, reached when no start
//! time can be read, and the `errno` check of the macOS
//! `os_process_is_zombie`.

#[cfg(target_os = "macos")]
use std::process::{Child, Command};

use chrono::{SecondsFormat, Utc};

use super::{os_process_start_time, process_matches};

/// Above the largest pid macOS (99 999) and Linux (2^22) assign, so no
/// process has it.
const UNUSED_PID: u32 = i32::MAX as u32;

fn now_rfc3339() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Nanos, true)
}

/// Kills and reaps the child on drop, so a failed assertion leaves no
/// process behind.
#[cfg(target_os = "macos")]
struct Reaped(Child);

#[cfg(target_os = "macos")]
impl Drop for Reaped {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn a_pid_that_names_no_process_does_not_match() {
    // No start time can be read, so the answer comes from `kill(pid, 0)`
    // failing with `ESRCH`.
    assert_eq!(os_process_start_time(UNUSED_PID), None);
    assert_eq!(
        process_matches(i64::from(UNUSED_PID), &now_rfc3339()),
        Some(false)
    );
}

/// launchd (pid 1) belongs to root. For another user's process
/// `proc_pidinfo(PROC_PIDTBSDINFO)` and `kill(1, 0)` (signal 0 tests
/// existence and permission and delivers nothing) both fail with `EPERM`,
/// not `ESRCH`: the process exists, so the answer is unknown (`None`).
#[cfg(target_os = "macos")]
#[test]
fn a_live_process_of_another_user_is_unknown_not_dead() {
    if nix::unistd::geteuid().is_root() {
        eprintln!("skipped: as root, proc_pidinfo reads the start time of pid 1");
        return;
    }
    assert_eq!(os_process_start_time(1), None);
    assert_eq!(process_matches(1, &now_rfc3339()), None);
}

/// A successful `proc_pidinfo` leaves `errno` unchanged, so `errno` can still
/// hold `ESRCH` from an earlier failed call. A running process must not read
/// as a zombie, and must still match its start time, in that state.
#[cfg(target_os = "macos")]
#[test]
fn a_running_child_is_not_a_zombie_while_errno_holds_an_earlier_esrch() {
    use nix::errno::Errno;

    let child = Reaped(
        Command::new("sleep")
            .arg("30")
            .spawn()
            .expect("spawn sleep"),
    );
    let pid = child.0.id();
    let started = os_process_start_time(pid)
        .expect("start time of a running child")
        .to_rfc3339_opts(SecondsFormat::Nanos, true);

    Errno::ESRCH.set();
    let zombie = super::os_process_is_zombie(pid);
    Errno::ESRCH.set();
    let matches = process_matches(i64::from(pid), &started);

    assert!(!zombie, "running child read as a zombie");
    assert_eq!(matches, Some(true));
}
