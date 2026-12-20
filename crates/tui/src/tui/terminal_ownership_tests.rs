//! Terminal ownership, run in re-executed copies of this test binary: `run`
//! without a controlling terminal, and job-control suspend without one and in
//! the foreground of a pseudo-terminal the test creates.
//!
//! Every child starts its own session (`setsid`) with stdin from `/dev/null`
//! and stdout and stderr on pipes. Raw mode, escape sequences and the
//! `SIGSTOP` that suspend sends to its own process group therefore reach only
//! the child and its pseudo-terminal. The parent sends `SIGCONT` or `SIGKILL`
//! only to the child's pid and waits for it with a bounded timeout.

use std::io::{Read as _, Write as _};
use std::os::unix::process::CommandExt as _;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use ratatui::backend::TestBackend;

use super::*;

const CHILD: &str = "OTTO_TUI_TERMINAL_OWNERSHIP_CHILD";
/// The bound on one child run.
const WAIT: Duration = Duration::from_secs(30);

/// `?1000`, `?1002` and `?1006` mouse reporting, bracketed paste, then the
/// Kitty keyboard flag.
const ENABLE: &[u8] = b"\x1b[?1000h\x1b[?1002h\x1b[?1006h\x1b[?2004h\x1b[>1u";
/// The reverse order of [`ENABLE`].
const RESTORE: &[u8] = b"\x1b[<1u\x1b[?2004l\x1b[?1006l\x1b[?1002l\x1b[?1000l";
const LEAVE_ALTERNATE_SCREEN: &[u8] = b"\x1b[?1049l";
const ENTER_ALTERNATE_SCREEN_AND_HIDE_CURSOR: &[u8] = b"\x1b[?1049h\x1b[?25l";

fn name_of<F: Fn()>(_: &F) -> String {
    let path = std::any::type_name::<F>();
    let path = path.strip_suffix("::{{closure}}").unwrap_or(path);
    path.split_once("::")
        .map_or(path, |(_, test)| test)
        .to_owned()
}

fn emit(bytes: &[u8]) {
    let mut stdout = io::stdout();
    stdout.write_all(bytes).unwrap();
    stdout.flush().unwrap();
}

fn mark(name: &str) {
    emit(format!("<mark:{name}>").as_bytes());
}

/// The bytes the child wrote between `<mark:start>` and `<mark:end>`.
fn between_marks(stdout: &[u8]) -> Vec<u8> {
    let find = |marker: &[u8]| {
        stdout
            .windows(marker.len())
            .position(|window| window == marker)
            .unwrap_or_else(|| {
                panic!(
                    "marker {} missing in {:?}",
                    String::from_utf8_lossy(marker),
                    String::from_utf8_lossy(stdout)
                )
            })
    };
    let start = find(b"<mark:start>") + b"<mark:start>".len();
    stdout[start..find(b"<mark:end>")].to_vec()
}

/// True when this process leads its own session and process group, so a
/// signal to process group 0 reaches only this process.
#[allow(unsafe_code)]
fn leads_own_session() -> bool {
    // SAFETY: getpid, getpgrp and getsid take no pointers.
    unsafe {
        let pid = libc::getpid();
        libc::getpgrp() == pid && libc::getsid(0) == pid
    }
}

fn current_thread() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

/// How a child run ended.
struct Outcome {
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    /// How often the child stopped. The first stop is continued with
    /// `SIGCONT`; a second stop is ended with `SIGKILL`.
    stops: usize,
    /// The exit status, or `None` when the child was killed.
    exit: Option<i32>,
}

impl Outcome {
    fn diagnostics(&self) -> String {
        format!(
            "stops {}, exit {:?}\nstdout: {}\nstderr: {}",
            self.stops,
            self.exit,
            String::from_utf8_lossy(&self.stdout),
            String::from_utf8_lossy(&self.stderr)
        )
    }
}

/// Runs `test` in a new session. With `terminal`, that descriptor becomes the
/// child's controlling terminal, which makes the child its foreground group.
#[allow(unsafe_code)]
fn run_child(test: &str, terminal: Option<libc::c_int>) -> Outcome {
    let mut command = Command::new(std::env::current_exe().expect("test binary"));
    command
        .args(["--exact", test, "--nocapture", "--test-threads=1"])
        .env(CHILD, "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // SAFETY: the closure runs between fork and exec and calls only the
    // async-signal-safe setsid and ioctl.
    unsafe {
        command.pre_exec(move || {
            if libc::setsid() == -1 {
                return Err(io::Error::last_os_error());
            }
            if let Some(fd) = terminal
                && libc::ioctl(fd, libc::TIOCSCTTY as _, 0) == -1
            {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = command.spawn().expect("start the child test process");
    let pid = libc::pid_t::try_from(child.id()).expect("pid");
    assert!(pid > 1, "signals go only to a started child");
    let mut stdout = child.stdout.take().expect("stdout");
    let mut stderr = child.stderr.take().expect("stderr");
    let out = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = stdout.read_to_end(&mut bytes);
        bytes
    });
    let err = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = stderr.read_to_end(&mut bytes);
        bytes
    });
    let (statuses, status) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        loop {
            let mut status = 0;
            // SAFETY: `status` is a valid out pointer for this call.
            let waited = unsafe { libc::waitpid(pid, &mut status, libc::WUNTRACED) };
            if waited == -1 {
                return;
            }
            let ended = libc::WIFEXITED(status) || libc::WIFSIGNALED(status);
            if statuses.send(status).is_err() || ended {
                return;
            }
        }
    });
    let deadline = Instant::now() + WAIT;
    let mut stops = 0;
    let mut killed = false;
    let exit = loop {
        let left = deadline.saturating_duration_since(Instant::now());
        let Ok(status) = status.recv_timeout(left.max(Duration::from_millis(1))) else {
            assert!(!killed, "the killed child was not reaped");
            // SAFETY: kill takes no pointers; `pid` is the started child.
            unsafe { libc::kill(pid, libc::SIGKILL) };
            killed = true;
            continue;
        };
        if libc::WIFSTOPPED(status) {
            stops += 1;
            let signal = if stops == 1 {
                libc::SIGCONT
            } else {
                libc::SIGKILL
            };
            // SAFETY: kill takes no pointers; `pid` is the started child.
            unsafe { libc::kill(pid, signal) };
            continue;
        }
        break libc::WIFEXITED(status).then(|| libc::WEXITSTATUS(status));
    };
    drop(child);
    Outcome {
        stdout: out.join().expect("stdout reader"),
        stderr: err.join().expect("stderr reader"),
        stops,
        exit: if killed { None } else { exit },
    }
}

/// The `Debug` text of the error a terminal operation returns when
/// `/dev/tty` cannot be opened because there is no controlling terminal.
fn no_terminal_error() -> String {
    format!(
        "{:?}",
        Err::<(), _>(ReplError::Input(
            io::Error::from_raw_os_error(libc::ENXIO).to_string()
        ))
    )
}

/// The child half of the scenarios without a controlling terminal. It stops
/// before the operation unless it leads its own session and `/dev/tty`
/// cannot be opened.
fn without_terminal(operation: impl FnOnce() -> String) {
    if !leads_own_session() || std::fs::File::open("/dev/tty").is_ok() {
        mark("unsafe");
        return;
    }
    mark("start");
    let result = operation();
    emit(result.as_bytes());
    mark("end");
}

#[test]
fn run_without_a_controlling_terminal_fails_before_writing_to_stdout() {
    if std::env::var_os(CHILD).is_some() {
        without_terminal(|| {
            current_thread().block_on(async {
                let workspace = tempfile::tempdir().unwrap();
                let sessions = tempfile::tempdir().unwrap();
                let controller = Arc::new(
                    otto_controller::fixtures::controller(workspace.path(), sessions.path()).await,
                );
                format!("{:?}", run(&controller, &CancellationToken::new()).await)
            })
        });
        return;
    }
    let outcome = run_child(&name_of(&|| {}), None);
    assert_eq!(outcome.exit, Some(0), "{}", outcome.diagnostics());
    assert_eq!(outcome.stops, 0, "{}", outcome.diagnostics());
    assert_eq!(
        String::from_utf8_lossy(&between_marks(&outcome.stdout)),
        no_terminal_error()
    );
}

#[test]
fn suspend_without_a_controlling_terminal_reports_the_open_error() {
    if std::env::var_os(CHILD).is_some() {
        without_terminal(|| {
            current_thread().block_on(async {
                let mut terminal = Terminal::new(TestBackend::new(20, 5)).unwrap();
                format!("{:?}", job_control::suspend(&mut terminal).await)
            })
        });
        return;
    }
    let outcome = run_child(&name_of(&|| {}), None);
    assert_eq!(outcome.exit, Some(0), "{}", outcome.diagnostics());
    assert_eq!(outcome.stops, 0, "{}", outcome.diagnostics());
    assert_eq!(
        String::from_utf8_lossy(&between_marks(&outcome.stdout)),
        no_terminal_error()
    );
}

/// The child half of the foreground scenario. It stops before suspending
/// unless it leads its own session and that session's terminal has this
/// process group in the foreground.
#[allow(unsafe_code)]
fn suspend_in_the_foreground() {
    use std::os::fd::AsRawFd;
    let foreground = std::fs::File::open("/dev/tty").map(|tty| {
        // SAFETY: the file owns a valid terminal descriptor.
        unsafe { libc::tcgetpgrp(tty.as_raw_fd()) }
    });
    // SAFETY: getpgrp takes no arguments.
    let group = unsafe { libc::getpgrp() };
    if !leads_own_session() || foreground.ok() != Some(group) {
        mark("unsafe");
        return;
    }
    mark("start");
    let result = current_thread().block_on(async {
        let mut terminal = Terminal::new(TestBackend::new(20, 5)).unwrap();
        job_control::suspend(&mut terminal).await
    });
    emit(format!("{result:?}").as_bytes());
    mark("end");
}

/// In the foreground, suspend restores the terminal, stops its process group
/// once, and after `SIGCONT` re-enters the alternate screen and input modes.
#[test]
#[allow(unsafe_code)]
fn suspend_in_the_foreground_stops_once_and_reenters_after_continue() {
    if std::env::var_os(CHILD).is_some() {
        suspend_in_the_foreground();
        return;
    }
    let (mut primary, mut secondary) = (-1, -1);
    // SAFETY: both out pointers are valid; the name, termios and window size
    // arguments may be null.
    let opened = unsafe {
        libc::openpty(
            &mut primary,
            &mut secondary,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    assert_eq!(opened, 0, "openpty failed: {}", io::Error::last_os_error());
    let outcome = run_child(&name_of(&|| {}), Some(secondary));
    // SAFETY: both descriptors came from openpty and are closed once; the
    // primary side stays open until the child has exited.
    unsafe {
        libc::close(secondary);
        libc::close(primary);
    }
    assert_eq!(outcome.exit, Some(0), "{}", outcome.diagnostics());
    assert_eq!(outcome.stops, 1, "{}", outcome.diagnostics());
    let expected = [
        RESTORE,
        LEAVE_ALTERNATE_SCREEN,
        ENTER_ALTERNATE_SCREEN_AND_HIDE_CURSOR,
        ENABLE,
        b"Ok(())",
    ]
    .concat();
    assert_eq!(
        String::from_utf8_lossy(&between_marks(&outcome.stdout)),
        String::from_utf8_lossy(&expected)
    );
}
