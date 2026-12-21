//! Native child processes with process-group lifetime control.
//!
//! Every child is the leader of a fresh process group. Once cancellation,
//! manager close, or leader exit starts cleanup, the group receives `SIGTERM`,
//! gets a bounded grace period, and is then killed if it remains alive. After
//! the leader is reaped, the group is probed again at intervals that grow from
//! 1 ms to 50 ms, so cleanup ends soon after the group is gone rather than at
//! the end of the grace.
//!
//! Ownership: `Manager` owns the set of running children. A `Manager` is
//! shared behind `&self` and is safe to use from any task.
//!
//! Cancellation: cancelling the token passed to `Manager::run_with_grace` starts
//! cooperative cleanup and makes the call return [`Error::Cancelled`] if it
//! wins the race with leader completion. The final child status is still
//! reported.
//!
//! Errors: only the fixed sandbox errors escape, never a message derived from
//! the request, so a launch failure cannot leak an argument or a path.

use std::collections::HashMap;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use nix::errno::Errno;
use nix::sys::signal::Signal;
use nix::unistd::{AccessFlags, Pid};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

#[cfg(any(test, target_os = "macos"))]
use super::DEFAULT_CANCELLATION_GRACE;
use super::{Error, Streams};

/// Bounds how long the post-exit drain waits for a descendant that inherited
/// the child's pipe. Signals are sent before it, so it only limits how long a
/// leaked descendant can hold the read side open.
const DRAIN_DEADLINE: Duration = Duration::from_secs(5);

/// How long the Darwin `EPERM` postcondition observation polls for the group
/// to disappear.
const GROUP_OBSERVATION_DEADLINE: Duration = Duration::from_millis(100);

/// How long each probe waits before the next.
const GROUP_OBSERVATION_INTERVAL: Duration = Duration::from_millis(1);

/// The longest wait between two probes of a group that is still present after
/// its leader was reaped, before `SIGKILL`. A group with a live descendant
/// therefore costs at most one probe per 50 ms during the grace.
const GROUP_RECHECK_MAX_INTERVAL: Duration = Duration::from_millis(50);

const PIPE_CHUNK: usize = 32 * 1024;

/// One child to launch. `path` is the program; `args` excludes `argv[0]`,
/// which is always `path` exactly as supplied.
#[derive(Debug, Clone)]
pub(crate) struct Spec {
    pub(crate) path: String,
    pub(crate) args: Vec<String>,
    pub(crate) directory: PathBuf,
    pub(crate) environment: Vec<String>,
    pub(crate) stdin: Option<Vec<u8>>,
}

/// How the child finished. `code` is `-1` and `signal` is the signal
/// description whenever `signaled` is set.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Outcome {
    pub(crate) code: i32,
    pub(crate) signaled: bool,
    pub(crate) signal: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CleanupTrigger {
    Completion,
    Cancellation,
    Close,
}

/// The single owner of process-group cleanup transitions.
#[derive(Debug, Default)]
struct Termination {
    trigger: Option<CleanupTrigger>,
    term_deadline: Option<Instant>,
    kill_sent: bool,
    observation_deadline: Option<Instant>,
    /// When `wait(2)` returned the leader's status.
    leader_reaped_at: Option<Instant>,
    group_gone: bool,
    settled: bool,
    failure: Option<Error>,
    /// Test-only: see [`Manager::simulated_eperm_after_reap`].
    #[cfg(test)]
    simulated_eperm_after_reap: Option<Duration>,
}

impl Termination {
    /// When the drain loop must next call [`Entry::advance_cleanup`], or
    /// `None` when no cleanup step is pending.
    ///
    /// - After `SIGKILL`: every [`GROUP_OBSERVATION_INTERVAL`], until the
    ///   observation deadline.
    /// - After the leader is reaped, while the group is not observed gone:
    ///   after a wait equal to the time since the reap, clamped to
    ///   [`GROUP_OBSERVATION_INTERVAL`]..=[`GROUP_RECHECK_MAX_INTERVAL`], and
    ///   no later than `term_deadline`. The probe times are then about 1, 2,
    ///   4, ... ms after the reap, and 50 ms apart from then on. Darwin
    ///   answers `EPERM` to the group probe for a short time after the reap
    ///   even when no member is left, and a descendant whose output does not
    ///   go to the pipes exits on `SIGTERM` without a pipe event. In both
    ///   cases waking only at `term_deadline` would delay the result by the
    ///   whole grace.
    /// - Otherwise: at `term_deadline`, when `SIGKILL` is due.
    fn cleanup_wake(&self, now: Instant) -> Option<Instant> {
        if self.settled || self.trigger.is_none() {
            return None;
        }
        if self.kill_sent {
            return Some(now + GROUP_OBSERVATION_INTERVAL);
        }
        let Some(reaped_at) = self.leader_reaped_at.filter(|_| !self.group_gone) else {
            return self.term_deadline;
        };
        let wait = now
            .saturating_duration_since(reaped_at)
            .clamp(GROUP_OBSERVATION_INTERVAL, GROUP_RECHECK_MAX_INTERVAL);
        let recheck = now + wait;
        Some(
            self.term_deadline
                .map_or(recheck, |deadline| deadline.min(recheck)),
        )
    }

    /// Sends `signal` to the process group led by `pid`. `None` is the null
    /// signal, which only checks whether the group still exists.
    fn kill_group(&self, pid: i32, signal: Option<Signal>) -> nix::Result<()> {
        let result = nix::sys::signal::kill(Pid::from_raw(-pid), signal);
        #[cfg(test)]
        if result == Err(Errno::ESRCH)
            && self
                .leader_reaped_at
                .zip(self.simulated_eperm_after_reap)
                .is_some_and(|(reaped_at, window)| Instant::now() < reaped_at + window)
        {
            return Err(Errno::EPERM);
        }
        result
    }
}

#[derive(Debug)]
struct Entry {
    pid: i32,
    cancellation_grace: Duration,
    termination: Mutex<Termination>,
    /// Wakes the drain loop when another task starts cleanup (`close`).
    /// Transitions made by the drain loop itself (`leader_completed`,
    /// `advance_cleanup`) do not notify: the loop re-reads the state at the
    /// top of its next iteration, and a stored permit would make the next
    /// `select!` return at once instead of sleeping until the cleanup wake.
    cleanup_changed: tokio::sync::Notify,
    /// Keeps this process group registered with `child_fence::Children`
    /// for the entry's lifetime, so a lease watchdog's fence action can kill
    /// it independently of this manager's own lifecycle.
    _fence_registration: otto_process::child_fence::Registration,
}

impl Entry {
    fn begin_cleanup(&self, trigger: CleanupTrigger) {
        let mut state = self.termination.lock().expect("termination state");
        if state.trigger.is_some() {
            return;
        }
        state.trigger = Some(trigger);
        state.term_deadline = Some(Instant::now() + self.cancellation_grace);
        signal_group(self.pid, Signal::SIGTERM, &mut state);
        settle_cleanup(&mut state);
        drop(state);
        self.cleanup_changed.notify_one();
    }

    fn leader_completed(&self) {
        let mut state = self.termination.lock().expect("termination state");
        let now = Instant::now();
        state.leader_reaped_at = Some(now);
        // Once wait(2) yields a status, completion is retained unless
        // cancellation already won the race. Close is only a cleanup trigger.
        if !matches!(state.trigger, Some(CleanupTrigger::Cancellation)) {
            state.trigger = Some(CleanupTrigger::Completion);
        }
        if state.term_deadline.is_none() {
            state.term_deadline = Some(now + self.cancellation_grace);
            signal_group(self.pid, Signal::SIGTERM, &mut state);
        }
        if !state.group_gone {
            match state.kill_group(self.pid, None) {
                Err(Errno::ESRCH) => state.group_gone = true,
                Ok(()) | Err(Errno::EPERM) => {}
                Err(_) => state.failure = Some(Error::ChildTerminate),
            }
        }
        settle_cleanup(&mut state);
    }

    fn advance_cleanup(&self) {
        let mut state = self.termination.lock().expect("termination state");
        if state.settled || state.trigger.is_none() {
            return;
        }
        match state.kill_group(self.pid, None) {
            Err(Errno::ESRCH) => state.group_gone = true,
            Ok(()) | Err(Errno::EPERM) => {}
            Err(_) => state.failure = Some(Error::ChildTerminate),
        }

        let now = Instant::now();
        if !state.group_gone
            && !state.kill_sent
            && state.term_deadline.is_some_and(|deadline| now >= deadline)
        {
            match state.kill_group(self.pid, Some(Signal::SIGKILL)) {
                // Darwin answers `EPERM` for an unreaped zombie in the group;
                // keep observing for `ESRCH` instead of failing immediately.
                Ok(()) | Err(Errno::EPERM) => {
                    state.kill_sent = true;
                    state.observation_deadline = Some(now + GROUP_OBSERVATION_DEADLINE);
                }
                Err(Errno::ESRCH) => state.group_gone = true,
                Err(_) => {
                    state.failure = Some(Error::ChildTerminate);
                    state.settled = true;
                }
            }
        }
        if state.kill_sent
            && !state.group_gone
            && state
                .observation_deadline
                .is_some_and(|deadline| now >= deadline)
        {
            state.failure = Some(Error::ChildTerminate);
            state.settled = true;
        }
        settle_cleanup(&mut state);
    }

    fn next_cleanup_wake(&self) -> Option<Instant> {
        self.termination
            .lock()
            .expect("termination state")
            .cleanup_wake(Instant::now())
    }

    fn settled(&self) -> bool {
        self.termination.lock().expect("termination state").settled
    }

    fn cancelled(&self) -> bool {
        matches!(
            self.termination.lock().expect("termination state").trigger,
            Some(CleanupTrigger::Cancellation)
        )
    }

    fn failure(&self) -> Option<Error> {
        self.termination
            .lock()
            .expect("termination state")
            .failure
            .clone()
    }

    /// Kills the group of a run whose drain loop ended before cleanup
    /// settled, because the run future was dropped. Tokio's `kill_on_drop`
    /// signals only the leader, so descendants would otherwise survive.
    fn abandon(&self) {
        let state = self
            .termination
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !state.settled && !state.group_gone {
            let _ = state.kill_group(self.pid, Some(Signal::SIGKILL));
        }
    }
}

/// Keeps one child in [`Manager`]'s active set for exactly as long as its
/// `run_with_grace` future exists. Dropping it, at the end of the run or when
/// the future is dropped mid-run, removes the child and wakes `close`, which
/// otherwise waits for an entry that nothing removes.
struct ActiveEntry<'a> {
    manager: &'a Manager,
    entry: Arc<Entry>,
}

impl Drop for ActiveEntry<'_> {
    fn drop(&mut self) {
        self.entry.abandon();
        self.manager
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .active
            .remove(&self.entry.pid);
        self.manager.progress.notify_all();
    }
}

fn signal_group(pid: i32, signal: Signal, state: &mut Termination) {
    match state.kill_group(pid, Some(signal)) {
        // `EPERM` matches the null-signal probes: the group still has a
        // member we cannot (or need not) signal, typically an unreaped
        // Darwin zombie between leader exit and `wait`. Failing here would
        // stick [`Error::ChildTerminate`] even after the group later vanishes.
        Ok(()) | Err(Errno::EPERM) => {}
        Err(Errno::ESRCH) => state.group_gone = true,
        Err(_) => state.failure = Some(Error::ChildTerminate),
    }
}

fn settle_cleanup(state: &mut Termination) {
    if state.leader_reaped_at.is_some() && state.group_gone {
        state.settled = true;
        // The group-gone postcondition was met; drop a transient signal error
        // from the unreaped-zombie window.
        state.failure = None;
    }
}

#[derive(Debug, Default)]
struct State {
    closing: bool,
    closed: bool,
    close_error: Option<Error>,
    active: HashMap<i32, Arc<Entry>>,
}

/// Launches children and guarantees their process groups are gone afterwards.
#[derive(Debug, Default)]
pub(crate) struct Manager {
    state: Mutex<State>,
    /// Signalled when a child leaves the active set and when `close` finishes.
    progress: Condvar,
    /// Test-only: for this long after the leader is reaped, a group signal
    /// that returns `ESRCH` reports `EPERM` instead. This reproduces the
    /// Darwin window in which a group with no member left still answers
    /// `EPERM`.
    #[cfg(test)]
    simulated_eperm_after_reap: Option<Duration>,
}

impl Manager {
    /// Runs `spec` to completion, forwarding its output into `streams`.
    ///
    /// Returns [`Error::Closed`] once [`Manager::close`] has begun, and
    /// [`Error::Cancelled`] when `cancel` fires. In the cancelled case the
    /// returned [`Outcome`] still describes how the child died.
    ///
    /// The macOS Seatbelt driver is the only library caller. Other drivers
    /// pass an explicit grace to [`Self::run_with_grace`], so this wrapper is
    /// omitted from those library builds. Tests in this module still compile it.
    #[cfg(any(test, target_os = "macos"))]
    pub(crate) async fn run(
        &self,
        spec: Spec,
        streams: Streams<'_>,
        cancel: &CancellationToken,
    ) -> (Outcome, Result<(), Error>) {
        self.run_with_grace(spec, streams, cancel, DEFAULT_CANCELLATION_GRACE)
            .await
    }

    /// Runs `spec` with a caller-selected grace between `SIGTERM` and
    /// `SIGKILL`.
    pub(crate) async fn run_with_grace(
        &self,
        spec: Spec,
        streams: Streams<'_>,
        cancel: &CancellationToken,
        cancellation_grace: Duration,
    ) -> (Outcome, Result<(), Error>) {
        if cancel.is_cancelled() {
            return (Outcome::default(), Err(Error::Cancelled));
        }
        let Ok(program) = resolve_executable(&spec) else {
            return (Outcome::default(), Err(Error::ChildLaunch));
        };

        let mut command = std::process::Command::new(&program);
        command.arg0(&spec.path);
        command.args(&spec.args);
        command.current_dir(&spec.directory);
        command.env_clear();
        for entry in &spec.environment {
            let (name, value) = entry.split_once('=').unwrap_or((entry.as_str(), ""));
            command.env(name, value);
        }
        command.stdin(if spec.stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        });
        command.stdout(Stdio::piped());
        command.stderr(Stdio::piped());
        command.process_group(0);

        let mut command = tokio::process::Command::from(command);
        command.kill_on_drop(true);

        let entry = {
            let mut state = self.state.lock().expect("process state");
            if state.closing {
                return (Outcome::default(), Err(Error::Closed));
            }
            if cancel.is_cancelled() {
                return (Outcome::default(), Err(Error::Cancelled));
            }
            let Ok(child) = command.spawn() else {
                return (Outcome::default(), Err(Error::ChildLaunch));
            };
            let Some(pid) = child.id() else {
                return (Outcome::default(), Err(Error::ChildLaunch));
            };
            let termination = Termination::default();
            #[cfg(test)]
            let termination = Termination {
                simulated_eperm_after_reap: self.simulated_eperm_after_reap,
                ..termination
            };
            let entry = Arc::new(Entry {
                pid: pid as i32,
                cancellation_grace,
                termination: Mutex::new(termination),
                cleanup_changed: tokio::sync::Notify::new(),
                _fence_registration: otto_process::child_fence::Children::register(
                    otto_process::child_fence::Children::global(),
                    pid as i32,
                    true,
                ),
            });
            state.active.insert(entry.pid, entry.clone());
            // The child is handed to the drain loop below while the lock is
            // held, so `close` can never miss a started child.
            (entry, child)
        };
        let (entry, mut child) = entry;
        // Declared after `child`, so on drop it runs first, while the leader
        // is not yet reaped and its group id cannot be reused.
        let _active = ActiveEntry {
            manager: self,
            entry: entry.clone(),
        };

        // Drive writes with draining: a child may produce output before reading input.
        let input = child.stdin.take();
        let write_input = async move {
            if let (Some(mut pipe), Some(bytes)) = (input, spec.stdin) {
                tokio::select! {
                    _ = cancel.cancelled() => {},
                    _ = async { let _ = pipe.write_all(&bytes).await; let _ = pipe.shutdown().await; } => {},
                }
            }
        };
        let ((outcome, failure), ()) =
            tokio::join!(drain(&mut child, streams, cancel, &entry), write_input);

        (outcome, failure.map_or(Ok(()), Err))
    }

    /// Cooperatively terminates every live group, waits for their executions
    /// to settle, and rejects later runs. Idempotent: concurrent and later
    /// callers wait for the first close and observe its result.
    ///
    /// Blocking: this waits for active executions, so it must not be called
    /// from the only worker thread of a current-thread runtime.
    pub(crate) fn close(&self) -> Result<(), Error> {
        let mut state = self.state.lock().expect("process state");
        if state.closing {
            while !state.closed {
                state = self.progress.wait(state).expect("process state");
            }
            return state.close_error.clone().map_or(Ok(()), Err);
        }
        state.closing = true;
        let active: Vec<Arc<Entry>> = state.active.values().cloned().collect();
        drop(state);

        for entry in &active {
            entry.begin_cleanup(CleanupTrigger::Close);
        }

        let mut state = self.state.lock().expect("process state");
        while !state.active.is_empty() {
            state = self.progress.wait(state).expect("process state");
        }
        let failure = active.iter().find_map(|entry| entry.failure());
        state.close_error = failure.clone();
        state.closed = true;
        drop(state);
        self.progress.notify_all();
        failure.map_or(Ok(()), Err)
    }
}

/// Copies both pipes while driving bounded process-group cleanup. The entry
/// remains active until the leader is reaped and the group is observed gone.
async fn drain(
    child: &mut tokio::process::Child,
    streams: Streams<'_>,
    cancel: &CancellationToken,
    entry: &Entry,
) -> (Outcome, Option<Error>) {
    let mut stdout = child.stdout.take();
    let mut stderr = child.stderr.take();
    let mut out_chunk = vec![0u8; PIPE_CHUNK];
    let mut err_chunk = vec![0u8; PIPE_CHUNK];
    let mut status = None;
    let mut failure = None;
    let mut cancellation_observed = false;
    let mut pipe_deadline = None;

    loop {
        entry.advance_cleanup();
        if status.is_some() && entry.settled() && stdout.is_none() && stderr.is_none() {
            break;
        }
        if pipe_deadline.is_some_and(|deadline| Instant::now() >= deadline) {
            stdout = None;
            stderr = None;
            continue;
        }

        let cleanup_wake = entry.next_cleanup_wake();
        let cleanup_changed = entry.cleanup_changed.notified();
        tokio::select! {
            biased;
            result = child.wait(), if status.is_none() => {
                match result {
                    Ok(exit) => status = Some(exit),
                    Err(_) => {
                        failure = failure.or(Some(Error::ChildWait));
                        status = Some(std::process::ExitStatus::default());
                    }
                }
                entry.leader_completed();
                pipe_deadline.get_or_insert_with(|| Instant::now() + DRAIN_DEADLINE);
            }
            () = cancel.cancelled(), if !cancellation_observed && status.is_none() => {
                cancellation_observed = true;
                entry.begin_cleanup(CleanupTrigger::Cancellation);
            }
            result = read_from(&mut stdout, &mut out_chunk), if stdout.is_some() => {
                match result {
                    Ok(0) => stdout = None,
                    Ok(count) => {
                        if streams.stdout.write_all(&out_chunk[..count]).is_err() {
                            failure = failure.or(Some(Error::ChildWait));
                            stdout = None;
                        }
                    }
                    Err(_) => {
                        failure = failure.or(Some(Error::ChildWait));
                        stdout = None;
                    }
                }
            }
            result = read_from(&mut stderr, &mut err_chunk), if stderr.is_some() => {
                match result {
                    Ok(0) => stderr = None,
                    Ok(count) => {
                        if streams.stderr.write_all(&err_chunk[..count]).is_err() {
                            failure = failure.or(Some(Error::ChildWait));
                            stderr = None;
                        }
                    }
                    Err(_) => {
                        failure = failure.or(Some(Error::ChildWait));
                        stderr = None;
                    }
                }
            }
            () = sleep_until(cleanup_wake), if cleanup_wake.is_some() => {}
            () = cleanup_changed => {}
            () = sleep_until(pipe_deadline), if pipe_deadline.is_some() => {}
        }
    }

    failure = failure.or_else(|| entry.failure());
    if entry.cancelled() {
        failure = Some(Error::Cancelled);
    }
    (status.map_or_else(Outcome::default, outcome_from), failure)
}

async fn read_from<R>(pipe: &mut Option<R>, buffer: &mut [u8]) -> std::io::Result<usize>
where
    R: tokio::io::AsyncRead + Unpin,
{
    match pipe {
        Some(pipe) => pipe.read(buffer).await,
        None => std::future::pending().await,
    }
}

async fn sleep_until(deadline: Option<Instant>) {
    match deadline {
        Some(deadline) => tokio::time::sleep_until(deadline).await,
        None => std::future::pending().await,
    }
}

fn outcome_from(status: std::process::ExitStatus) -> Outcome {
    use std::os::unix::process::ExitStatusExt;
    if let Some(signal) = status.signal() {
        return Outcome {
            code: -1,
            signaled: true,
            signal: signal_description(signal),
        };
    }
    Outcome {
        code: status.code().unwrap_or(-1),
        signaled: false,
        signal: String::new(),
    }
}

/// Resolves `spec.path`: a name containing a separator is used verbatim, and a
/// bare name is looked up only in the request's own `PATH`, never the host's.
fn resolve_executable(spec: &Spec) -> Result<PathBuf, Error> {
    if spec.path.contains('/') {
        return Ok(PathBuf::from(&spec.path));
    }
    let request_path = spec
        .environment
        .iter()
        .find_map(|entry| entry.strip_prefix("PATH="))
        .ok_or(Error::ChildLaunch)?;
    let base = std::path::absolute(&spec.directory).map_err(|_| Error::ChildLaunch)?;

    let directories: Vec<&str> = if request_path.is_empty() {
        vec![""]
    } else {
        request_path.split(':').collect()
    };
    for directory in directories {
        let directory = if directory.is_empty() { "." } else { directory };
        let directory = Path::new(directory);
        let directory = if directory.is_absolute() {
            directory.to_path_buf()
        } else {
            base.join(directory)
        };
        let candidate = directory.join(&spec.path);
        match std::fs::metadata(&candidate) {
            Ok(info) if !info.is_dir() => {}
            _ => continue,
        }
        if nix::unistd::access(&candidate, AccessFlags::X_OK).is_ok() {
            return Ok(candidate);
        }
    }
    Err(Error::ChildLaunch)
}

/// Go's `syscall.Signal.String()` on Darwin. Otto surfaces these strings in
/// tool output, so they are reproduced rather than the `SIGKILL` spelling.
fn signal_description(signal: i32) -> String {
    const NAMES: [&str; 32] = [
        "signal 0",
        "hangup",
        "interrupt",
        "quit",
        "illegal instruction",
        "trace/BPT trap",
        "abort trap",
        "EMT trap",
        "floating point exception",
        "killed",
        "bus error",
        "segmentation fault",
        "bad system call",
        "broken pipe",
        "alarm clock",
        "terminated",
        "urgent I/O condition",
        "suspended (signal)",
        "suspended",
        "continued",
        "child exited",
        "stopped (tty input)",
        "stopped (tty output)",
        "I/O possible",
        "cputime limit exceeded",
        "filesize limit exceeded",
        "virtual timer expired",
        "profiling timer expired",
        "window size changes",
        "information request",
        "user defined signal 1",
        "user defined signal 2",
    ];
    usize::try_from(signal)
        .ok()
        .and_then(|index| NAMES.get(index))
        .map_or_else(|| format!("signal {signal}"), |name| (*name).to_owned())
}

#[cfg(test)]
mod tests;
