//! Local read-only workflow requests retain the originating session scope.
use super::*;

#[tokio::test]
async fn workflow_reads_do_not_initialize_storage_and_report_corruption() {
    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    // Building a runner may initialize workflow storage. Give the observer an
    // independent configured home after that setup, without deleting open DBs.
    let runtime_builder = otto::fixtures::builder(workspace.path(), sessions.path());
    let runtime = otto::fixtures::initial_runtime(&runtime_builder);
    let session = runtime_builder.create_session(&runtime).unwrap();
    let runner = runtime_builder
        .build_runner(&session, &runtime)
        .await
        .unwrap();
    let runtime_info = runtime_builder.runtime_info(&runtime);
    let home = tempfile::tempdir().unwrap();
    let mut builder = otto::fixtures::builder(workspace.path(), sessions.path());
    builder.shared_mut().home = home.path().to_string_lossy().into_owned();
    let controller = Arc::new(Controller::new(
        builder,
        true,
        session,
        runner,
        runtime_info,
    ));
    let info = controller.info();
    let ticket = Ticket {
        workspace: info.workspace,
        session: info.session_id,
        surface: 0,
        generation: 0,
    };
    let db = home.path().join(".otto/workflows.db");
    assert!(!db.exists());
    let reply = local(controller.clone(), &ticket, Request::WorkflowObserver(None))
        .await
        .unwrap();
    assert!(
        matches!(reply, Reply::WorkflowObserver(snapshot) if snapshot.runs.is_empty() && snapshot.selected.is_none())
    );
    let reply = local(controller.clone(), &ticket, Request::WorkflowActivity)
        .await
        .unwrap();
    assert!(matches!(
        reply,
        Reply::WorkflowActivity {
            running: 0,
            waiting: 0
        }
    ));
    assert!(!db.exists());
    let mut stale = ticket.clone();
    stale.session = "stale-session".into();
    for request in [Request::WorkflowObserver(None), Request::WorkflowActivity] {
        let error = local(controller.clone(), &stale, request)
            .await
            .unwrap_err();
        assert!(error.contains("session changed"));
    }
    std::fs::create_dir_all(db.parent().unwrap()).unwrap();
    std::fs::write(&db, b"invalid workflow database").unwrap();
    for request in [Request::WorkflowObserver(None), Request::WorkflowActivity] {
        assert!(local(controller.clone(), &ticket, request).await.is_err());
    }
    assert_eq!(std::fs::read(db).unwrap(), b"invalid workflow database");
}
