//! Local read-only workflow requests retain the originating session scope.
use super::*;

#[tokio::test]
async fn workflow_reads_do_not_initialize_storage_and_report_corruption() {
    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    // Building a runner may initialize workflow storage. Give the observer an
    // independent configured home after that setup, without deleting open DBs.
    let runtime_builder = otto_runtime::fixtures::builder(workspace.path(), sessions.path());
    let runtime = otto_runtime::fixtures::initial_runtime(&runtime_builder);
    let session = runtime_builder.create_session(&runtime).unwrap();
    let runner = runtime_builder
        .build_runner(&session, &runtime)
        .await
        .unwrap();
    let runtime_info = runtime_builder.runtime_info(&runtime);
    let home = tempfile::tempdir().unwrap();
    let mut builder = otto_runtime::fixtures::builder(workspace.path(), sessions.path());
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
    for limit in [0, 100] {
        let reply = local(controller.clone(), &ticket, Request::WorkflowRuns { limit })
            .await
            .unwrap();
        assert!(matches!(
            reply,
            Reply::WorkflowRuns(list) if list.runs.is_empty() && list.running == 0 && list.waiting == 0
        ));
    }
    let reply = local(
        controller.clone(),
        &ticket,
        Request::WorkflowRun("none".into()),
    )
    .await
    .unwrap();
    assert!(matches!(reply, Reply::WorkflowRun { run, detail: None } if run == "none"));
    let step = Request::WorkflowStep {
        run: "none".into(),
        step: "s".into(),
    };
    let reply = local(controller.clone(), &ticket, step).await.unwrap();
    assert!(
        matches!(reply, Reply::WorkflowStep { run, step, detail: None } if (run.as_str(), step.as_str()) == ("none", "s"))
    );
    let transcript = Request::WorkflowTranscript {
        run: "none".into(),
        step: "s".into(),
    };
    let reply = local(controller.clone(), &ticket, transcript)
        .await
        .unwrap();
    assert!(matches!(
        reply,
        Reply::WorkflowTranscript { run, step, transcript: None } if (run.as_str(), step.as_str()) == ("none", "s")
    ));
    let events = Request::WorkflowEvents {
        run: "none".into(),
        after: 0,
    };
    let reply = local(controller.clone(), &ticket, events).await.unwrap();
    assert!(matches!(reply, Reply::WorkflowEvents { run, page: None } if run == "none"));
    assert!(!db.exists());
    let mut stale = ticket.clone();
    stale.session = "stale-session".into();
    let reads = || {
        [
            Request::WorkflowRuns { limit: 0 },
            Request::WorkflowRun("none".into()),
            Request::WorkflowStep {
                run: "none".into(),
                step: "s".into(),
            },
            Request::WorkflowTranscript {
                run: "none".into(),
                step: "s".into(),
            },
            Request::WorkflowEvents {
                run: "none".into(),
                after: 0,
            },
        ]
    };
    for request in reads() {
        let error = local(controller.clone(), &stale, request)
            .await
            .unwrap_err();
        assert!(error.contains("session changed"));
    }
    std::fs::create_dir_all(db.parent().unwrap()).unwrap();
    std::fs::write(&db, b"invalid workflow database").unwrap();
    for request in reads() {
        assert!(local(controller.clone(), &ticket, request).await.is_err());
    }
    assert_eq!(std::fs::read(db).unwrap(), b"invalid workflow database");
}
