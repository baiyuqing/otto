//! `close_resources`, the admission loop of `migrate`, and the session
//! command receipt.

use super::*;

#[tokio::test]
async fn close_resources_cancels_running_subagent_tasks_and_keeps_the_session_open() {
    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let controller = controller(workspace.path(), sessions.path()).await;
    let tasks = controller.subagent_tasks().expect("sub-agents enabled");
    let cancel = CancellationToken::new();
    let task = tasks
        .add(
            otto_subagent::tasks::Task {
                prompt: "long running".into(),
                ..Default::default()
            },
            Some(cancel.clone()),
            None,
        )
        .unwrap();
    tasks.mark_running(&task.id, chrono::Utc::now());

    controller.close_resources().await;

    assert!(cancel.is_cancelled());
    assert!(controller.current_session_opt().is_some());
}

/// The admission loop retries while another operation holds admission, and
/// migrates once it is released.
#[tokio::test(start_paused = true)]
async fn migrate_waits_for_an_active_operation_and_then_closes_the_session() {
    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let controller = controller(workspace.path(), sessions.path()).await;
    let admission = controller.begin_operation().unwrap();
    let migration = controller.migrate();
    tokio::pin!(migration);
    // Polls the migration until its first retry delay is pending; the clock
    // only advances while every task waits.
    assert!(
        tokio::time::timeout(Duration::from_millis(5), &mut migration)
            .await
            .is_err(),
        "migrate must wait while an operation holds admission"
    );
    assert!(controller.current_session_opt().is_some());
    drop(admission);
    let warnings = tokio::time::timeout(Duration::from_secs(60), &mut migration)
        .await
        .expect("migrate ends after the admission is released");
    assert!(warnings.is_empty(), "{warnings:?}");
    assert!(
        controller.current_session_opt().is_none(),
        "migrate requests the close and its admission performs it"
    );
}

#[tokio::test(start_paused = true)]
async fn migrate_on_a_closed_controller_returns_no_warnings_at_once() {
    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let controller = controller(workspace.path(), sessions.path()).await;
    controller.close().unwrap();
    let warnings = tokio::time::timeout(Duration::from_secs(60), controller.migrate())
        .await
        .expect("a closed controller is not retried");
    assert_eq!(warnings, Vec::<String>::new());
}

#[tokio::test]
async fn the_session_command_receipt_is_written_to_the_current_session() {
    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let controller = controller(workspace.path(), sessions.path()).await;
    assert_eq!(controller.session_custom_data("otto.session_command"), None);
    controller
        .write_session_command_receipt("request-7")
        .await
        .unwrap();
    let receipt: serde_json::Value = serde_json::from_str(
        &controller
            .session_custom_data("otto.session_command")
            .expect("receipt"),
    )
    .unwrap();
    assert_eq!(
        receipt,
        serde_json::json!({"schemaVersion": 1, "command": "create", "requestId": "request-7"})
    );

    controller.close().unwrap();
    assert_eq!(
        controller.write_session_command_receipt("request-8").await,
        Err(CLOSED.to_string())
    );
}
