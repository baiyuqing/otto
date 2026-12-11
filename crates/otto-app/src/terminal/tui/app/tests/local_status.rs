use super::*;

#[test]
fn local_status_completion_requests_redraw_only_for_visible_changes() {
    let (mut app, _remote) = app();
    app.enqueue(lifecycle::LOCAL_STATUS_SURFACE, Request::LocalStatus);
    let (ticket, _) = app.requests.pop().unwrap();
    let unchanged = backend::LocalStatus {
        info: app.info.clone(),
        tasks: app.tasks.clone(),
        skill_names: app.skill_names.clone(),
        unresolved_input_ids: Vec::new(),
    };
    assert!(!app.apply_completion(Completion {
        ticket,
        mutation: false,
        result: Ok(Reply::LocalStatus(unchanged)),
    }));

    app.enqueue(lifecycle::LOCAL_STATUS_SURFACE, Request::LocalStatus);
    let (ticket, _) = app.requests.pop().unwrap();
    let changed = backend::LocalStatus {
        info: app.info.clone(),
        tasks: app.tasks.clone(),
        skill_names: vec!["new-skill".into()],
        unresolved_input_ids: Vec::new(),
    };
    assert!(app.apply_completion(Completion {
        ticket,
        mutation: false,
        result: Ok(Reply::LocalStatus(changed)),
    }));
}

#[tokio::test]
async fn background_status_is_bounded_refreshes_recovery_and_retries_after_failure() {
    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let controller =
        Arc::new(otto_runtime::fixtures::controller(workspace.path(), sessions.path()).await);
    let mut app = App::new(&Backend::Local(&controller));
    let record = controller
        .prepare_input(
            "recover this input",
            otto_core::model::InputDelivery::Direct,
        )
        .unwrap();
    controller
        .update_input_submission(&record.id, "accepted", None)
        .unwrap();
    controller
        .prepare_input("another draft", otto_core::model::InputDelivery::Direct)
        .unwrap();
    for _ in 0..20 {
        app.poll_local_status();
    }
    assert_eq!(
        app.requests.len(),
        1,
        "slow status reads must not accumulate"
    );
    let (ticket, request) = app.requests.pop().unwrap();
    assert!(matches!(request, Request::LocalStatus));
    let mut driver = Driver::new(backend::Connection::Local(controller.clone()));
    driver.submit(ticket, request);
    assert!(app.apply_completion(driver.next().await));
    let notices: Vec<_> = app
        .entries
        .iter()
        .filter(|entry| entry.raw.contains("/recover"))
        .collect();
    assert_eq!(notices.len(), 1);
    assert!(notices[0].raw.contains("Unconfirmed input delivery: 2"));
    assert!(notices[0].raw.contains("/inputs"));
    assert!(!notices[0].raw.contains(&record.id));
    let entry_count = app.entries.len();
    app.poll_local_status();
    let (ticket, request) = app.requests.pop().unwrap();
    driver.submit(ticket, request);
    assert!(
        !app.apply_completion(driver.next().await),
        "an unchanged status must not request a redraw"
    );
    assert_eq!(
        app.entries.len(),
        entry_count,
        "unchanged statuses are not repeated"
    );

    app.poll_local_status();
    let (ticket, _) = app.requests.pop().unwrap();
    assert!(!app.apply_completion(Completion {
        ticket,
        mutation: false,
        result: Err("read unavailable".into()),
    }));
    assert_eq!(
        app.entries.len(),
        entry_count,
        "keep the last good state on read failure"
    );
    app.poll_local_status();
    assert_eq!(app.requests.len(), 1, "the next timer tick retries");
}

#[tokio::test]
async fn background_status_rejects_old_scopes_and_generations_and_preserves_live_usage() {
    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let controller = otto_runtime::fixtures::controller(workspace.path(), sessions.path()).await;
    let mut app = App::new(&Backend::Local(&controller));
    app.poll_local_status();
    let (ticket, _) = app.requests.pop().unwrap();
    let mut status = backend::local_status(&controller);
    status.info.session_name = "stale result".into();
    app.invalidate_reads();
    app.apply_completion(Completion {
        ticket,
        mutation: false,
        result: Ok(Reply::LocalStatus(status)),
    });
    assert_ne!(app.info.session_name, "stale result");

    app.poll_local_status();
    let (ticket, _) = app.requests.pop().unwrap();
    let status = backend::local_status(&controller);
    app.info.session_id = "another-session".into();
    app.apply_completion(Completion {
        ticket,
        mutation: false,
        result: Ok(Reply::LocalStatus(status)),
    });
    assert_eq!(app.info.session_id, "another-session");

    app.info = controller.info();
    app.invalidate_reads();
    app.start_turn();
    app.usage.input_tokens = 1000;
    app.poll_local_status();
    let (ticket, _) = app.requests.pop().unwrap();
    let status = backend::local_status(&controller);
    app.apply_completion(Completion {
        ticket,
        mutation: false,
        result: Ok(Reply::LocalStatus(status)),
    });
    assert_eq!(
        app.usage.input_tokens, 1000,
        "an older snapshot cannot overwrite streamed usage"
    );

    app.poll_local_status();
    let (ticket, _) = app.requests.pop().unwrap();
    let status = backend::local_status(&controller);
    app.end_turn();
    app.apply_completion(Completion {
        ticket,
        mutation: false,
        result: Ok(Reply::LocalStatus(status)),
    });
    assert_eq!(
        app.usage.input_tokens, 1000,
        "turn end invalidates in-flight snapshots"
    );
}

fn status_with(app: &App, tasks: Vec<otto_runtime::subagent::tasks::Task>) -> backend::LocalStatus {
    backend::LocalStatus {
        info: app.info.clone(),
        tasks,
        skill_names: app.skill_names.clone(),
        unresolved_input_ids: Vec::new(),
    }
}

fn reported(app: &mut App) -> String {
    let mut bytes = Vec::new();
    app.program_status.flush(&mut bytes);
    String::from_utf8(bytes).unwrap()
}

/// The count reported to the terminal follows the background status request
/// that both the idle loop and the turn loop issue on their timers.
#[test]
fn local_status_completion_reports_outstanding_subagent_tasks() {
    use otto_runtime::subagent::tasks::{Task, TaskStatus};
    let task = |id: &str, status| Task {
        id: id.into(),
        status,
        ..Task::default()
    };
    let (mut app, _remote) = app();
    reported(&mut app);
    let apply = |app: &mut App, tasks| {
        app.enqueue(lifecycle::LOCAL_STATUS_SURFACE, Request::LocalStatus);
        let (ticket, _) = app.requests.pop().unwrap();
        let status = status_with(app, tasks);
        assert!(app.apply_completion(Completion {
            ticket,
            mutation: false,
            result: Ok(Reply::LocalStatus(status)),
        }));
    };
    apply(
        &mut app,
        vec![
            task("a", TaskStatus::Running),
            task("b", TaskStatus::Queued),
            task("c", TaskStatus::Succeeded),
        ],
    );
    let two = reported(&mut app);
    assert!(two.contains("state=working:id=subagents:app=otto"), "{two}");
    assert!(two.contains("msg=MiBhY3RpdmU="), "{two}");
    apply(
        &mut app,
        vec![
            task("a", TaskStatus::Succeeded),
            task("b", TaskStatus::Running),
        ],
    );
    assert!(reported(&mut app).contains("msg=MSBhY3RpdmU="));
    apply(&mut app, vec![task("b", TaskStatus::Failed)]);
    assert_eq!(
        reported(&mut app),
        "\x1b]7501;state=clear:id=subagents\x1b\\"
    );
}
