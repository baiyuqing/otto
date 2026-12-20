//! `Children` and `Registration` `Debug` output, the per-registry id sequence
//! that lets one `Registration` drop only its own entry, and process-group
//! signaling by `kill_all` and `kill_all_without_blocking`: a registered group
//! leader takes every other member of its group down with it.

use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::process::{Child, Command, ExitStatus};
use std::sync::Arc;
use std::time::{Duration, Instant};

use nix::sys::signal::Signal;
use nix::unistd::{Pid, getpgid};

use super::{Children, Registration};

/// Upper bound for each wait on a child.
const DEADLINE: Duration = Duration::from_secs(10);

/// A `sleep 30` child that is killed and reaped on drop, so a failed
/// assertion leaves no process behind. `Child::kill` sends nothing to a
/// child this test has already reaped.
struct SleepChild(Child);

impl SleepChild {
    /// Starts `sleep 30`; `process_group` is passed to
    /// `CommandExt::process_group` (0 makes the child lead a new group).
    fn spawn(process_group: Option<i32>) -> Self {
        let mut command = Command::new("sleep");
        command.arg("30");
        if let Some(pgid) = process_group {
            command.process_group(pgid);
        }
        SleepChild(command.spawn().expect("spawn sleep"))
    }

    fn pid(&self) -> i32 {
        i32::try_from(self.0.id()).expect("pid fits in i32")
    }

    /// The exit status once the child has exited, or `None` when it is still
    /// running after `DEADLINE`.
    fn exit_status(&mut self) -> Option<ExitStatus> {
        let deadline = Instant::now() + DEADLINE;
        loop {
            if let Some(status) = self.0.try_wait().expect("try_wait") {
                return Some(status);
            }
            if Instant::now() >= deadline {
                return None;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn assert_killed(&mut self, what: &str) {
        let status = self.exit_status();
        assert_eq!(
            status.map(|status| status.signal()),
            Some(Some(Signal::SIGKILL as i32)),
            "{what}: expected exit by SIGKILL within {DEADLINE:?}, got {status:?}"
        );
    }
}

impl Drop for SleepChild {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn children_debug_names_the_type_and_hides_the_registry() {
    assert_eq!(format!("{:?}", Children::new()), "Children { .. }");
}

#[test]
fn registrations_on_one_registry_get_ids_0_1_2_shown_by_debug() {
    let children = Arc::new(Children::new());
    // This test never calls `kill_all`, so the registered pid is never
    // signaled; `i32::MAX` is above every pid macOS and Linux assign.
    let registrations: Vec<Registration> = (0..3)
        .map(|_| Children::register(&children, i32::MAX, false))
        .collect();

    let debug: Vec<String> = registrations.iter().map(|r| format!("{r:?}")).collect();

    assert_eq!(
        debug,
        [
            "Registration { id: 0 }",
            "Registration { id: 1 }",
            "Registration { id: 2 }",
        ]
    );
}

#[test]
fn dropping_one_registration_leaves_the_next_one_registered() {
    let children = Arc::new(Children::new());
    let mut first = SleepChild::spawn(None);
    let mut second = SleepChild::spawn(None);
    let first_registration = Children::register(&children, first.pid(), false);
    let _second_registration = Children::register(&children, second.pid(), false);

    drop(first_registration);
    children.kill_all();

    second.assert_killed("child of the kept registration");
    std::thread::sleep(Duration::from_millis(100));
    assert!(
        first.0.try_wait().expect("try_wait").is_none(),
        "child of the dropped registration was killed"
    );
}

/// Starts a group leader and a second member of its group, registers the
/// leader with `process_group = true`, runs `kill` and asserts that both
/// processes exit by `SIGKILL`. Signaling only the leader's pid would leave
/// the second member running.
fn assert_kill_reaches_every_group_member(kill: impl FnOnce(&Children)) {
    let children = Arc::new(Children::new());
    let mut leader = SleepChild::spawn(Some(0));
    let pgid = leader.pid();
    let mut member = SleepChild::spawn(Some(pgid));
    assert_eq!(
        getpgid(Some(Pid::from_raw(member.pid()))).expect("getpgid"),
        Pid::from_raw(pgid),
        "second child did not join the leader's process group"
    );
    let _registration = Children::register(&children, pgid, true);

    kill(&children);

    leader.assert_killed("group leader");
    member.assert_killed("second member of the group");
}

#[test]
fn kill_all_signals_the_whole_process_group_of_a_group_registration() {
    assert_kill_reaches_every_group_member(Children::kill_all);
}

#[test]
fn kill_all_without_blocking_signals_the_whole_process_group_of_a_group_registration() {
    assert_kill_reaches_every_group_member(|children| {
        assert!(children.kill_all_without_blocking());
    });
}
