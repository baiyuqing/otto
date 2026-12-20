//! Registry construction variants, the recorded parent session path, the
//! update counter, the notification inbox accessors and the parent message
//! fields.

use std::sync::atomic::Ordering;

use otto_core::inbox::Notification;

use super::*;

/// A recorder that keeps every `(context, task id)` pair it is given.
#[derive(Default)]
struct Recording {
    calls: Mutex<Vec<(TaskContext, String)>>,
}

impl Recorder for Recording {
    fn upsert(&self, context: &TaskContext, task: &Task) {
        self.calls
            .lock()
            .expect("the recording lock is intact")
            .push((context.clone(), task.id.clone()));
    }
}

impl Recording {
    fn calls(&self) -> Vec<(TaskContext, String)> {
        self.calls
            .lock()
            .expect("the recording lock is intact")
            .clone()
    }
}

fn context() -> TaskContext {
    TaskContext {
        parent_session: "s1".into(),
        parent_session_path: "<sessions>/s1.jsonl".into(),
        workspace: "<workspace>".into(),
        pid: 1,
        process_started_at: "2026-01-01T00:00:00Z".into(),
    }
}

#[test]
fn debug_output_reports_the_task_count() {
    let tasks = Tasks::new();
    assert_eq!(format!("{tasks:?}"), "Tasks { len: 0, .. }");
    tasks.add(Task::default(), None, None).expect("add");
    assert_eq!(format!("{tasks:?}"), "Tasks { len: 1, .. }");
}

/// `with_recorder_from` both starts the id counter and records every add.
#[test]
fn with_recorder_from_continues_the_counter_and_records() {
    let recording = Arc::new(Recording::default());
    let tasks =
        Tasks::with_recorder_from(Arc::clone(&recording) as Arc<dyn Recorder>, context(), 5);

    let task = tasks.add(Task::default(), None, None).expect("add");

    assert_eq!(task.id, "t6");
    assert_eq!(recording.calls(), [(context(), "t6".to_string())]);
}

/// A non-empty resolver result replaces the construction-time path; an empty
/// one leaves the construction-time path in place.
#[test]
fn the_parent_session_path_resolver_replaces_the_path_only_when_non_empty() {
    let recording = Arc::new(Recording::default());
    let resolved = Arc::new(Mutex::new(String::new()));
    let resolver_value = Arc::clone(&resolved);
    let tasks = Tasks::with_recorder(Arc::clone(&recording) as Arc<dyn Recorder>, context())
        .with_parent_session_path_resolver(Arc::new(move || {
            resolver_value.lock().expect("resolver lock").clone()
        }));

    tasks.add(Task::default(), None, None).expect("add");
    *resolved.lock().expect("resolver lock") = "<sessions>/s1-written.jsonl".into();
    tasks.add(Task::default(), None, None).expect("add");

    let calls = recording.calls();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0].0, context());
    assert_eq!(calls[0].1, "t1");
    assert_eq!(
        calls[1].0,
        TaskContext {
            parent_session_path: "<sessions>/s1-written.jsonl".into(),
            ..context()
        }
    );
    assert_eq!(calls[1].1, "t2");
}

#[test]
fn a_task_name_of_exactly_64_characters_is_accepted() {
    let tasks = Tasks::new();
    let longest = "n".repeat(64);

    let task = tasks
        .add(
            Task {
                name: longest.clone(),
                ..Task::default()
            },
            None,
            None,
        )
        .expect("64 characters is within the limit");
    let error = tasks
        .add(
            Task {
                name: "m".repeat(65),
                ..Task::default()
            },
            None,
            None,
        )
        .expect_err("65 characters is over the limit");

    assert_eq!(task.name, longest);
    assert!(matches!(error, TaskError::Invalid(_)), "{error}");
}

/// Every change increments the update counter by one.
#[test]
fn each_change_increments_the_update_counter() {
    let tasks = Tasks::new();
    let updates = tasks.updates();
    assert_eq!(*updates.borrow(), 0);

    let task = tasks.add(Task::default(), None, None).expect("add");
    assert_eq!(*updates.borrow(), 1);
    tasks.finish(&task.id, TaskStatus::Succeeded, Utc::now(), "done", "");
    assert_eq!(*updates.borrow(), 2);
}

#[test]
fn pending_and_the_inbox_accessor_see_queued_notifications() {
    let tasks = Tasks::new();
    assert_eq!(tasks.pending(), 0);
    assert!(tasks.notifications_inbox().is_empty());

    for text in ["first", "second"] {
        tasks
            .notifications()
            .enqueue(Notification {
                task_id: "t1".into(),
                text: text.into(),
                ..Notification::default()
            })
            .expect("enqueue");
    }

    assert_eq!(tasks.pending(), 2);
    let texts: Vec<String> = tasks
        .notifications_inbox()
        .snapshot()
        .into_iter()
        .map(|notification| notification.text)
        .collect();
    assert_eq!(texts, ["first", "second"]);
}

/// The parent message notification carries the canonical task id even when
/// the caller used the task's name, the message kind and no usage.
#[test]
fn a_parent_message_names_the_canonical_task_id() {
    let tasks = Tasks::new();
    let task = tasks
        .add(
            Task {
                name: "reviewer".into(),
                ..Task::default()
            },
            None,
            None,
        )
        .expect("add");

    let id = tasks
        .send_message("reviewer", "look at main")
        .expect("send");

    assert_eq!(id, task.id);
    let queued = tasks.child_inbox(&task.id).expect("mailbox").snapshot();
    assert_eq!(queued.len(), 1);
    assert_eq!(queued[0].task_id, "t1");
    assert_eq!(queued[0].kind, Some(NotificationKind::Message));
    assert_eq!(queued[0].text, "[parent-message] look at main");
    assert_eq!(queued[0].usage, None);
    let allowance = tasks.report_allowance(&task.id).expect("allowance");
    assert_eq!(allowance.load(Ordering::SeqCst), REPORT_BUDGET + 1);
}

/// A migration whose save status is unknown may have reached the new mailbox,
/// so the registry switches to it instead of reporting a failure.
#[test]
fn a_mailbox_migration_with_unknown_commit_status_installs_the_new_mailbox() {
    let tasks = Tasks::new();
    let task = tasks.add(Task::default(), None, None).expect("add");
    tasks.send_message(&task.id, "queued early").expect("send");
    let uncertain = Arc::new(Inbox::default());
    uncertain.set_persist(Box::new(|_| {
        Err(otto_core::mailbox::PersistError::unknown("directory sync"))
    }));

    tasks
        .replace_child_inbox(&task.id, uncertain.clone())
        .expect("an unknown commit status is not a failure");

    let current = tasks.child_inbox(&task.id).expect("mailbox");
    let texts: Vec<String> = current
        .snapshot()
        .into_iter()
        .map(|notification| notification.text)
        .collect();
    assert_eq!(texts, ["[parent-message] queued early"]);
    // The registry now writes to the new mailbox.
    let error = tasks
        .send_message(&task.id, "second")
        .expect_err("the new mailbox reports unknown commits");
    assert!(matches!(error, TaskError::CommitUnknown(_)), "{error}");
}
