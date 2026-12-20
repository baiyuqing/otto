//! Input recovery records and the turn queue journal.

use super::*;
use crate::input_submissions::Submission;
use crate::turn_queue::{QueuedPrompt, TurnQueue, restored_notice};
use otto_core::inbox::Notification;
use otto_core::mailbox::InMemoryMailbox;
use otto_core::model::InputDelivery;

#[tokio::test]
async fn debug_forms_of_input_records_show_only_the_id() {
    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let controller = controller(workspace.path(), sessions.path()).await;
    let submission = controller
        .prepare_input("private draft", InputDelivery::Direct)
        .unwrap();
    assert_eq!(
        format!("{submission:?}"),
        format!("Submission {{ id: {:?}, .. }}", submission.id)
    );
    let delayed = controller.prepare_delayed_prompt("later draft").unwrap();
    assert_eq!(
        format!("{delayed:?}"),
        format!("DelayedPrompt {{ id: {:?}, .. }}", delayed.id)
    );
}

#[tokio::test]
async fn a_record_of_another_workspace_is_not_listed_even_with_the_same_session_id() {
    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let controller = controller(workspace.path(), sessions.path()).await;
    let own = controller
        .prepare_input("own text", InputDelivery::Direct)
        .unwrap();
    let mut foreign = own.clone();
    foreign.id = "foreign-record".into();
    foreign.workspace = "/fictitious/other-workspace".into();
    controller
        .current_session()
        .handle()
        .append_input_submissions(&serde_json::to_string(&foreign).unwrap())
        .unwrap();
    let mut other_session = own.clone();
    other_session.id = "other-session-record".into();
    other_session.session = "another-session-id".into();
    controller
        .current_session()
        .handle()
        .append_input_submissions(&serde_json::to_string(&other_session).unwrap())
        .unwrap();

    let ids: Vec<String> = controller
        .input_submissions()
        .unwrap()
        .into_iter()
        .map(|record: Submission| record.id)
        .collect();
    assert_eq!(ids, [own.id]);
}

#[test]
fn a_journal_entry_without_an_input_id_is_dropped() {
    let journal = Arc::new(InMemoryMailbox::new(None));
    journal
        .enqueue(Notification {
            id: String::new(),
            task_id: "turn-1".into(),
            text: r#"{"text":"orphan"}"#.into(),
            ..Notification::default()
        })
        .unwrap();
    let queue = TurnQueue::new(journal.clone());
    assert_eq!(queue.pending(), Vec::<QueuedPrompt>::new());
    assert!(journal.queued().is_empty(), "the entry is removed");
}

#[test]
fn the_restore_notice_of_one_prompt_without_an_image_has_no_image_sentence() {
    let prompt = QueuedPrompt {
        input_id: "a".into(),
        turn_id: String::new(),
        text: "first".into(),
        channel: None,
        origin: None,
        image_dropped: false,
        input_provenance: None,
    };
    assert_eq!(
        restored_notice(&[prompt]),
        "Otto stopped before 1 queued prompt could run. It now run in the order they were \
         queued, starting with the next message."
    );
}
