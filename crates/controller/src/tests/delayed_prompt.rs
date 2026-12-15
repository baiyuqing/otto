use super::*;
use otto_core::model::{InputDelivery, InputProvenance, InputSource, Role};
use otto_transcript::Session;

#[tokio::test]
async fn waiting_prompt_is_redacted_and_visible_only_in_history() {
    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let controller = controller(workspace.path(), sessions.path()).await;
    let session = controller.current_session();
    session.append(user("prior turn")).await.unwrap();
    let before = controller.context_report().unwrap().sections;

    let secret_fixture = "synthetic-fixture-value-908";
    let raw = format!("waiting with client_secret={secret_fixture}");
    let delayed = controller.prepare_delayed_prompt(&raw).unwrap();
    let history = controller.history();
    assert_eq!(history.len(), 2);
    let projected = &history[1];
    assert_eq!(projected.id, delayed.id);
    assert_eq!(projected.input_id, delayed.id);
    assert_eq!(projected.role, Role::User);
    assert_eq!(projected.context_type, DELAYED_PROMPT_CONTEXT_TYPE);
    assert_eq!(
        projected.input_provenance,
        Some(InputProvenance::local(InputSource::Tui))
    );
    assert!(projected.text().starts_with("waiting with"));
    assert!(!projected.text().contains(secret_fixture));
    assert!(!format!("{delayed:?}").contains("waiting with"));
    assert!(
        session
            .handle()
            .input_submission_events()
            .unwrap()
            .iter()
            .all(|event| !event.contains(secret_fixture))
    );
    assert_eq!(session.messages().len(), 1);
    assert_eq!(controller.context_report().unwrap().sections, before);

    let _ = controller.memory_command("remember", "");
    let receipts = session.handle().local_commands();
    assert_eq!(receipts.len(), 1);
    assert_eq!(receipts[0].after_messages, 1);
}

#[tokio::test]
async fn replacement_and_withdrawal_append_under_the_same_id_and_survive_reopen() {
    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let controller = controller(workspace.path(), sessions.path()).await;
    let delayed = controller.prepare_delayed_prompt("original").unwrap();
    delayed.replace_text("edited").unwrap();
    let history = controller.history();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].id, delayed.id);
    assert_eq!(history[0].text(), "edited");

    let session = controller.current_session();
    let path = session.path();
    let builder = controller.builder().clone();
    controller.close().unwrap();
    let (reopened, _) = Controller::open(builder.clone(), Path::new(&path))
        .await
        .unwrap();
    assert_eq!(reopened.history()[0].text(), "edited");
    assert_eq!(
        reopened.input_submissions().unwrap()[0].state,
        WAITING_FOR_MODEL
    );

    let next = reopened.prepare_delayed_prompt("withdraw me").unwrap();
    next.replace_text("edited before withdrawal").unwrap();
    next.withdraw().unwrap();
    assert!(next.replace_text("do not resurrect").is_err());
    assert_eq!(reopened.history().len(), 1);
    assert_eq!(reopened.history()[0].id, delayed.id);
    let events = reopened
        .current_session()
        .handle()
        .input_submission_events()
        .unwrap();
    assert_eq!(events.len(), 5);
    reopened.close().unwrap();
    let (reopened, _) = Controller::open(builder, Path::new(&path)).await.unwrap();
    assert_eq!(reopened.history().len(), 1);
    let records = reopened.input_submissions().unwrap();
    assert_eq!(records[1].id, next.id);
    assert_eq!(records[1].state, "withdrawn");
    assert_eq!(records[1].text, "edited before withdrawal");
}

#[tokio::test]
async fn real_input_and_normal_delivery_hide_waiting_projection() {
    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let controller = controller(workspace.path(), sessions.path()).await;
    let delayed = controller.prepare_delayed_prompt("waiting").unwrap();
    let mut actual = user("delivered");
    actual.input_id = delayed.id.clone();
    controller.current_session().append(actual).await.unwrap();
    let history = controller.history();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].text(), "delivered");

    let accepted = controller.prepare_delayed_prompt("accepted").unwrap();
    assert_eq!(controller.history().len(), 2);
    controller
        .update_input_submission(&accepted.id, "accepted", Some(InputDelivery::Direct))
        .unwrap();
    assert_eq!(controller.history().len(), 1);
    assert!(accepted.withdraw().is_err());
}

#[tokio::test]
async fn closed_native_session_does_not_redirect_withdrawal() {
    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let controller = controller(workspace.path(), sessions.path()).await;
    let delayed = controller
        .prepare_delayed_prompt("in the old session")
        .unwrap();
    let original = controller.current_session();
    controller.new_session().await.unwrap();
    assert!(delayed.withdraw().is_err());
    assert!(controller.input_submissions().unwrap().is_empty());
    assert!(controller.history().is_empty());
    let events = original.handle().input_submission_events().unwrap();
    assert_eq!(events.len(), 1);
    assert!(events[0].contains(WAITING_FOR_MODEL));
}
