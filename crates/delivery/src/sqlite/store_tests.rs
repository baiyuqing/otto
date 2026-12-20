//! Refusals, idempotent retries and read-back state of the receipt store,
//! observed through its public methods.

use super::*;
use crate::tests::binding;
use std::os::unix::fs::PermissionsExt;

const WORKTREE: &str = "/target/.otto/delivery-worktrees/delivery-1";
const TASK_CONFLICT: &str = "delivery task binding conflicts with existing receipt";
const ALREADY_TERMINAL: &str = "delivery task is already terminal";

fn store_with_task(approval_id: &str) -> ReceiptStore {
    let store = ReceiptStore::in_memory();
    add_task(&store, approval_id);
    store
}

fn add_task(store: &ReceiptStore, approval_id: &str) -> StoredTask {
    store.prepare(binding(approval_id)).unwrap();
    store
        .begin_task(approval_id, "source", "target", Path::new(WORKTREE))
        .unwrap()
}

#[test]
fn open_restricts_an_existing_parent_directory_to_the_owner() {
    let directory = tempfile::tempdir().unwrap();
    let parent = directory.path().join("shared");
    std::fs::create_dir(&parent).unwrap();
    std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o755)).unwrap();
    ReceiptStore::open(&parent.join("delivery-receipts.db")).unwrap();
    let mode = std::fs::metadata(&parent).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o700);
}

#[test]
fn bind_session_refuses_an_empty_session_or_a_relative_worktree() {
    let store = ReceiptStore::in_memory();
    store.prepare(binding("approval-1")).unwrap();
    for (session_id, worktree) in [("", WORKTREE), ("session-1", "relative/worktree")] {
        assert_eq!(
            store
                .bind_session("approval-1", session_id, Path::new(worktree))
                .unwrap_err(),
            "delivery session binding is invalid",
            "{session_id:?} {worktree}"
        );
    }
    assert_eq!(store.session("approval-1").unwrap(), None);
}

#[test]
fn begin_task_refuses_an_empty_session_or_a_relative_worktree() {
    let store = ReceiptStore::in_memory();
    store.prepare(binding("approval-1")).unwrap();
    for (source, target, worktree) in [
        ("", "target", WORKTREE),
        ("source", "", WORKTREE),
        ("source", "target", "relative/worktree"),
    ] {
        assert_eq!(
            store
                .begin_task("approval-1", source, target, Path::new(worktree))
                .unwrap_err(),
            "delivery task binding is invalid",
            "{source:?} {target:?} {worktree}"
        );
    }
    assert_eq!(store.task("approval-1").unwrap(), None);
}

#[test]
fn begin_task_retry_with_the_same_binding_returns_the_existing_task() {
    let store = ReceiptStore::in_memory();
    let first = add_task(&store, "approval-1");
    assert_eq!(first.state, TaskState::Running);
    assert_eq!(
        store
            .begin_task("approval-1", "source", "target", Path::new(WORKTREE))
            .unwrap(),
        first
    );
}

#[test]
fn begin_task_retry_that_changes_one_bound_fact_is_refused() {
    let store = ReceiptStore::in_memory();
    let first = add_task(&store, "approval-1");
    for (source, target, worktree) in [
        ("other", "target", WORKTREE),
        ("source", "other", WORKTREE),
        (
            "source",
            "target",
            "/target/.otto/delivery-worktrees/delivery-2",
        ),
    ] {
        assert_eq!(
            store
                .begin_task("approval-1", source, target, Path::new(worktree))
                .unwrap_err(),
            TASK_CONFLICT,
            "{source} {target} {worktree}"
        );
    }
    assert_eq!(store.task("approval-1").unwrap(), Some(first));
}

#[test]
fn finish_task_repeat_with_the_same_outcome_returns_the_terminal_task() {
    let store = store_with_task("approval-1");
    let finished = store
        .finish_task("approval-1", TaskState::Succeeded, "done", "")
        .unwrap();
    assert_eq!(
        store
            .finish_task("approval-1", TaskState::Succeeded, "done", "")
            .unwrap(),
        finished
    );
}

#[test]
fn finish_task_repeat_that_changes_one_outcome_field_is_refused() {
    let store = store_with_task("approval-1");
    let finished = store
        .finish_task("approval-1", TaskState::Succeeded, "done", "")
        .unwrap();
    for (state, result, error) in [
        (TaskState::Failed, "done", ""),
        (TaskState::Succeeded, "other", ""),
        (TaskState::Succeeded, "done", "boom"),
    ] {
        assert_eq!(
            store
                .finish_task("approval-1", state, result, error)
                .unwrap_err(),
            ALREADY_TERMINAL,
            "{state:?} {result:?} {error:?}"
        );
    }
    assert_eq!(store.task("approval-1").unwrap(), Some(finished));
}

#[test]
fn failed_and_canceled_tasks_read_back_with_their_state() {
    let store = ReceiptStore::in_memory();
    for (approval_id, state) in [
        ("approval-1", TaskState::Failed),
        ("approval-2", TaskState::Canceled),
    ] {
        add_task(&store, approval_id);
        let finished = store
            .finish_task(approval_id, state, "", "stopped")
            .unwrap();
        assert_eq!(finished.state, state);
        assert_eq!(finished.error, "stopped");
        assert_eq!(store.task(approval_id).unwrap().unwrap().state, state);
    }
}

#[test]
fn a_row_with_a_pid_but_no_recorded_start_time_counts_as_gone() {
    let store = ReceiptStore::in_memory();
    store.prepare(binding("approval-1")).unwrap();
    store.begin("approval-1").unwrap();
    store
        .begin_task("approval-1", "source", "target", Path::new(WORKTREE))
        .unwrap();
    // The pid of this live process, without the start time that proves it
    // is the same process that wrote the row.
    store.set_owner_for_test("approval-1", i64::from(std::process::id()), "");
    assert_eq!(store.mark_interrupted_unknown().unwrap(), 1);
    assert_eq!(store.mark_running_tasks_unknown().unwrap(), 1);
    assert_eq!(
        store.get("approval-1").unwrap().unwrap().state,
        ReceiptState::Unknown
    );
    assert_eq!(
        store.task("approval-1").unwrap().unwrap().state,
        TaskState::Unknown
    );
}
