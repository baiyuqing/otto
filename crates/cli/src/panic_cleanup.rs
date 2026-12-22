//! Cleanup that runs on panic, installed by `main`.
//!
//! Release builds use `panic = "abort"`, so `Drop` does not run on panic.
//! This hook kills the registered child process groups (sandboxed bash and
//! MCP stdio servers, which rely on `kill_on_drop`) and resets the terminal
//! input modes (mouse reporting and bracketed paste). ratatui's own hook,
//! chained later by `ratatui::try_init` and therefore run first, restores raw
//! mode and the alternate screen. Locks, file descriptors and the
//! `otto serve` socket file need no hook: the kernel releases them, and
//! `server/listen.rs` removes a stale socket at the next start.

use otto_process::child_fence::Children;

/// Installs the panic hook when the build aborts on panic.
///
/// Under unwind the hook is skipped: `Drop` guards run, and a panicking tokio
/// task ends only that task, so killing every child would affect a process
/// that keeps running.
pub fn install() {
    if !cfg!(panic = "abort") {
        return;
    }
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        cleanup(Children::global());
        previous(info);
    }));
}

fn cleanup(children: &Children) {
    children.kill_all_without_blocking();
    otto_tui::tui::reset_terminal_input_modes_after_panic();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::process::{CommandExt, ExitStatusExt};
    use std::process::{Child, Command};
    use std::sync::Arc;

    fn sleeping_process_group() -> (Child, i32) {
        let child = Command::new("/bin/sleep")
            .arg("10")
            .process_group(0)
            .spawn()
            .expect("spawn sleep");
        let pid = i32::try_from(child.id()).expect("pid");
        (child, pid)
    }

    #[test]
    fn cleanup_kills_every_registered_process_group() {
        let children = Arc::new(Children::new());
        let (mut child, pid) = sleeping_process_group();
        let _registration = Children::register(&children, pid, true);
        cleanup(&children);
        let status = child.wait().expect("wait");
        assert_eq!(status.signal(), Some(9));
    }

    /// The test profile unwinds on panic, so `install` must leave the panic
    /// hook alone: a panicking thread must not kill registered children.
    #[test]
    fn install_adds_no_hook_when_panics_unwind() {
        let (mut child, pid) = sleeping_process_group();
        let registration = Children::register(Children::global(), pid, true);
        install();
        let panicked = std::thread::spawn(|| panic!("synthetic panic")).join();
        assert!(panicked.is_err());
        // Leaves time for a wrongly sent SIGKILL to take effect.
        std::thread::sleep(std::time::Duration::from_millis(200));
        let exited = child.try_wait().expect("try_wait");
        drop(registration);
        let _ = child.kill();
        let _ = child.wait();
        assert!(exited.is_none(), "{exited:?}");
    }
}
