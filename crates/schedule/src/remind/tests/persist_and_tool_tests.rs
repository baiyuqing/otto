//! Tests for the sidecar file operations, `deleting_session`, the fired
//! notification id, the tool definitions and the argument limits of `remind`.

use std::os::unix::fs::PermissionsExt;

use super::{outcome, persist_setup, persisted, publish_fault, tool_and_inbox};
use crate::remind::*;
use otto_core::mailbox::{Inbox, PersistError as MailboxPersistError};
use otto_core::model::EffectCertainty;
use otto_tool::testutil::run;

fn eio() -> String {
    std::io::Error::from_raw_os_error(libc::EIO).to_string()
}

/// The error the platform reports for `unlink` on a directory: `EPERM` on
/// macOS, `EISDIR` on Linux. Read from a throwaway directory so the expected
/// text does not depend on the platform.
fn unlink_directory_error(parent: &Path) -> String {
    let probe = parent.join("probe-directory");
    std::fs::create_dir(&probe).expect("create probe directory");
    let error = std::fs::remove_file(&probe).expect_err("unlink of a directory fails");
    std::fs::remove_dir(&probe).expect("remove probe directory");
    error.to_string()
}

#[test]
fn a_failed_publish_reports_the_step_and_the_os_error_as_text() {
    let (_directory, path, _inbox) = persist_setup();
    let (plan, ops) = publish_fault(PublishStep::Rename);

    let error = replace_private_with(&path, b"[]", ops.as_ref()).expect_err("rename fails");

    plan.assert_all_fired();
    assert_eq!(error, format!("persist reminders: {}", eio()));
    assert!(!path.exists());
}

#[test]
fn a_temporary_name_that_cannot_be_unlinked_stops_the_save() {
    let (directory, path, _inbox) = persist_setup();
    let temp = directory.path().join("session.reminders.json.tmp");
    std::fs::create_dir(&temp).expect("directory in place of the temporary file");
    std::fs::write(temp.join("entry"), b"x").expect("fill directory");
    let expected = unlink_directory_error(directory.path());

    let error = replace_private_with(&path, b"[]", &PosixPublish).expect_err("unlink fails");

    assert_eq!(error, format!("write reminders: {expected}"));
    assert!(!path.exists());
    assert!(
        temp.join("entry").exists(),
        "the directory is left in place"
    );
}

#[test]
fn the_mailbox_replace_writes_a_private_file() {
    let (_directory, path, _inbox) = persist_setup();
    std::fs::write(&path, b"old").expect("previous body");

    replace_private_mailbox_with(&path, b"[1]", &PosixPublish).expect("replace");

    assert_eq!(std::fs::read(&path).expect("read"), b"[1]");
    let mode = std::fs::metadata(&path)
        .expect("metadata")
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
}

#[test]
fn the_mailbox_replace_maps_failures_to_commit_states() {
    let (_directory, path, _inbox) = persist_setup();

    let (plan, ops) = publish_fault(PublishStep::Rename);
    let before = replace_private_mailbox_with(&path, b"[1]", ops.as_ref()).expect_err("rename");
    plan.assert_all_fired();
    assert_eq!(
        before,
        MailboxPersistError::before(format!("persist reminders: {}", eio()))
    );
    assert!(!path.exists());

    let (plan, ops) = publish_fault(PublishStep::DirSync);
    let unknown = replace_private_mailbox_with(&path, b"[2]", ops.as_ref()).expect_err("dir sync");
    plan.assert_all_fired();
    assert_eq!(
        unknown,
        MailboxPersistError::unknown(format!("sync reminder directory: {}", eio()))
    );
    assert_eq!(std::fs::read(&path).expect("renamed body"), b"[2]");
}

#[test]
fn the_mailbox_remove_deletes_the_file_and_accepts_a_missing_one() {
    let (_directory, path, _inbox) = persist_setup();
    std::fs::write(&path, b"[]").expect("sidecar");

    remove_private_mailbox_with(&path, &PosixPublish).expect("remove existing");
    assert!(!path.exists());

    remove_private_mailbox_with(&path, &PosixPublish).expect("remove missing");
    assert!(!path.exists());
}

#[test]
fn the_mailbox_remove_reports_an_unlink_failure_before_commit() {
    let (directory, path, _inbox) = persist_setup();
    std::fs::create_dir(&path).expect("directory in place of the sidecar");
    let expected = unlink_directory_error(directory.path());

    let error = remove_private_mailbox_with(&path, &PosixPublish).expect_err("unlink fails");

    assert_eq!(
        error,
        MailboxPersistError::before(format!("remove {}: {expected}", path.display()))
    );
    assert!(path.is_dir());
}

#[test]
fn the_mailbox_remove_directory_sync_state_depends_on_whether_a_file_was_removed() {
    let (_directory, path, _inbox) = persist_setup();
    let reason = format!("sync mailbox directory {}: {}", path.display(), eio());

    std::fs::write(&path, b"[]").expect("sidecar");
    let (plan, ops) = publish_fault(PublishStep::DirSync);
    let removed = remove_private_mailbox_with(&path, ops.as_ref()).expect_err("dir sync");
    plan.assert_all_fired();
    assert_eq!(removed, MailboxPersistError::unknown(reason.clone()));
    assert!(!path.exists());

    let (plan, ops) = publish_fault(PublishStep::DirSync);
    let missing = remove_private_mailbox_with(&path, ops.as_ref()).expect_err("dir sync");
    plan.assert_all_fired();
    assert_eq!(missing, MailboxPersistError::before(reason));
}

#[tokio::test]
async fn a_cancel_whose_sidecar_cannot_be_removed_fails_and_keeps_the_timer() {
    let (directory, path, inbox) = persist_setup();
    std::fs::create_dir(&path).expect("directory in place of the sidecar");
    let expected = unlink_directory_error(directory.path());
    let reminders = Reminders::with_persist(inbox, path.clone());
    let item = StoredReminder {
        id: "r1".into(),
        fire_at: Utc::now() + TimeDelta::minutes(1),
        message: "keep armed".into(),
    };
    reminders.arm(item, false).expect("arm without persistence");

    let error = reminders.cancel("r1").expect_err("remove fails");

    assert_eq!(error, format!("remove reminders: {expected}"));
    let ids: Vec<String> = reminders.list().into_iter().map(|item| item.id).collect();
    assert_eq!(ids, ["r1"]);
    assert!(path.is_dir());
}

#[tokio::test]
async fn deleting_a_session_runs_the_delete_and_drops_timers_without_saving() {
    let (_directory, path, inbox) = persist_setup();
    let reminders = Reminders::with_persist(inbox.clone(), path.clone());
    reminders
        .schedule(Duration::from_secs(60), "pending".into())
        .expect("schedule");
    let calls = AtomicUsize::new(0);

    let result = reminders.deleting_session(|| {
        calls.fetch_add(1, Ordering::SeqCst);
        Ok(())
    });

    assert_eq!(result, Ok(()));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(reminders.list().is_empty());
    let stored = persisted(&path);
    assert_eq!(stored.len(), 1, "success does not rewrite the sidecar");
    assert_eq!(stored[0].message, "pending");
    assert!(inbox.is_empty());
}

#[tokio::test]
async fn a_failed_session_delete_returns_its_error_and_keeps_timers() {
    let (_directory, path, inbox) = persist_setup();
    let reminders = Reminders::with_persist(inbox, path.clone());
    reminders
        .schedule(Duration::from_secs(60), "pending".into())
        .expect("schedule");
    let calls = AtomicUsize::new(0);

    let result = reminders.deleting_session(|| {
        calls.fetch_add(1, Ordering::SeqCst);
        Err("archive failed".to_string())
    });

    assert_eq!(result, Err("archive failed".to_string()));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let messages: Vec<String> = reminders
        .list()
        .into_iter()
        .map(|item| item.message)
        .collect();
    assert_eq!(messages, ["pending"]);
    let armed = reminders.inner.armed.lock().expect(STATE_MUTEX);
    assert!(!armed[0].token.is_cancelled());
}

#[tokio::test]
async fn a_timer_fired_again_after_a_resume_is_queued_once() {
    // `Inner::fire` documents that the notification id is derived from the
    // timer id and fire time, so a second firing of the same timer is not
    // queued twice by an inbox that deduplicates on the id.
    let inbox = Arc::new(Inbox::default());
    let reminders = Reminders::new(inbox.clone());
    let item = StoredReminder {
        id: "r1".into(),
        fire_at: Utc::now() + TimeDelta::minutes(1),
        message: "once".into(),
    };
    reminders.arm(item.clone(), false).expect("arm");
    reminders.inner.fire("r1");
    reminders.arm(item.clone(), false).expect("arm again");
    reminders.inner.fire("r1");

    let queued = inbox.drain().expect("drain mailbox");
    assert_eq!(queued.len(), 1, "{queued:?}");
    assert_eq!(queued[0].text, "[timer] once");
    assert_eq!(
        queued[0].id,
        format!("remind:r1:{}", item.fire_at.timestamp_millis())
    );
}

fn schema(definition: &ToolDefinition) -> serde_json::Value {
    let raw = definition.parameters.as_ref().expect("parameters");
    serde_json::from_str(raw.get()).expect("schema JSON")
}

#[test]
fn the_definitions_name_the_three_tools_with_their_schemas() {
    let definitions = definitions();
    let names: Vec<&str> = definitions.iter().map(|item| item.name.as_str()).collect();
    assert_eq!(names, ["remind", "remind_status", "remind_cancel"]);

    assert_eq!(definitions[0], remind_definition());
    assert_eq!(definitions[1], remind_status_definition());
    assert_eq!(definitions[2], remind_cancel_definition());

    assert!(definitions[0].description.starts_with(
        "Schedule a reminder that arrives later as a [timer] message and starts a wake turn."
    ));
    assert!(
        definitions[0]
            .description
            .contains("(at most 8 at once, 1 to 3600 seconds)")
    );
    assert_eq!(
        schema(&definitions[0]),
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "seconds": {
                    "type": "integer",
                    "description": "Delay before the reminder fires, from 1 to 3600."
                },
                "message": {
                    "type": "string",
                    "description": "What to tell the next wake turn, at most 500 characters."
                }
            },
            "required": ["seconds", "message"]
        })
    );

    assert_eq!(
        definitions[1].description,
        "List the timers outstanding in this session: one line each with the id, how long \
         until it fires, and the message. Use the id with remind_cancel."
    );
    assert_eq!(
        schema(&definitions[1]),
        json!({"type": "object", "additionalProperties": false, "properties": {}})
    );

    assert_eq!(
        definitions[2].description,
        "Cancel one outstanding timer by id, as remind_status lists it. The timer never \
         fires and is dropped from the session."
    );
    assert_eq!(
        schema(&definitions[2]),
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "id": {
                    "type": "string",
                    "description": "The timer id, as remind_status lists it."
                }
            },
            "required": ["id"]
        })
    );
}

#[test]
fn the_registered_tools_advertise_the_same_definitions_in_order() {
    let reminders = Arc::new(Reminders::new(Arc::new(Inbox::default())));

    let advertised: Vec<ToolDefinition> = tools(&reminders)
        .iter()
        .map(|tool| tool.definition())
        .collect();

    assert_eq!(advertised, definitions());
    let names: Vec<&str> = advertised.iter().map(|item| item.name.as_str()).collect();
    assert_eq!(names, ["remind", "remind_status", "remind_cancel"]);
}

#[tokio::test]
async fn the_bounds_of_seconds_and_message_length_are_accepted() {
    let longest = "é".repeat(500);
    for (seconds, message) in [(1, "x"), (3600, "x"), (60, longest.as_str())] {
        let (tool, reminders, _inbox) = tool_and_inbox();
        let arguments = json!({"seconds": seconds, "message": message}).to_string();

        let result = run(&tool, &arguments).await;

        assert!(!result.is_error, "{seconds}: {result:?}");
        assert_eq!(
            result.content,
            format!("scheduled r1 in {seconds}s: {message}")
        );
        let listed = reminders.list();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].message, message);
        reminders.stop();
    }
}

#[tokio::test]
async fn one_past_each_bound_is_rejected_before_scheduling() {
    let too_long = "é".repeat(501);
    for (seconds, message, expected) in [
        (0, "x", "seconds must be between 1 and 3600"),
        (3601, "x", "seconds must be between 1 and 3600"),
        (
            60,
            too_long.as_str(),
            "message is longer than 500 characters",
        ),
    ] {
        let (tool, reminders, _inbox) = tool_and_inbox();
        let arguments = json!({"seconds": seconds, "message": message}).to_string();

        let result = run(&tool, &arguments).await;

        assert!(result.is_error, "{seconds}: {result:?}");
        assert_eq!(result.content, expected);
        assert_eq!(
            outcome(&result).effect_certainty,
            EffectCertainty::NotStarted
        );
        assert!(reminders.list().is_empty());
    }
}
