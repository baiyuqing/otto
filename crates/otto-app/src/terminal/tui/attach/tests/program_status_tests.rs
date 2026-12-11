use super::*;

fn status(ui: &mut Ui<'_>) -> String {
    let mut bytes = Vec::new();
    ui.app.program_status.flush(&mut bytes);
    String::from_utf8(bytes).unwrap()
}
fn record(state: &str) -> String {
    format!("\x1b]7501;state={state}:app=otto\x1b\\")
}

#[tokio::test]
async fn attached_frames_approval_and_disconnect_report_real_lifecycle() {
    let remote = Remote::offline(vec![]);
    let cancel = CancellationToken::new();
    let mut ui = attached_ui(&remote, &cancel).await;
    assert_eq!(status(&mut ui), record("idle"));
    ui.app.start_turn();
    ui.on_frame(Ok(Some(WireEvent {
        event_type: "approval_requested".into(),
        approval_id: "synthetic".into(),
        ..Default::default()
    })));
    assert_eq!(
        status(&mut ui),
        record("working") + &record("blocked:kind=permission")
    );
    ui.on_frame(Ok(Some(WireEvent {
        event_type: "approval_decided".into(),
        approval_id: "synthetic".into(),
        ..Default::default()
    })));
    assert_eq!(status(&mut ui), record("working"));
    ui.disconnect();
    assert_eq!(status(&mut ui), record("idle"));
}

#[tokio::test]
async fn attached_completion_survives_later_disconnect() {
    let remote = Remote::offline(vec![]);
    let cancel = CancellationToken::new();
    let mut ui = attached_ui(&remote, &cancel).await;
    status(&mut ui);
    ui.app.start_turn();
    status(&mut ui);
    ui.app
        .finish_turn(otto_platform::program_status::Completion::Succeeded);
    assert_eq!(status(&mut ui), record("done"));
    ui.disconnect();
    assert!(status(&mut ui).is_empty());
}

#[tokio::test]
async fn attached_compaction_error_and_cancellation_are_not_success() {
    let remote = Remote::offline(vec![]);
    let cancel = CancellationToken::new();
    let mut ui = attached_ui(&remote, &cancel).await;
    status(&mut ui);
    ui.app.start_turn();
    status(&mut ui);
    ui.on_compact(Err(Error::Unreachable("synthetic".into())));
    assert_eq!(status(&mut ui), record("error"));
    ui.app.start_turn();
    status(&mut ui);
    ui.on_compact(Ok(None));
    assert_eq!(status(&mut ui), record("idle"));
}

#[tokio::test]
async fn attached_task_snapshots_report_outstanding_subagent_tasks() {
    let remote = Remote::offline(vec![]);
    let cancel = CancellationToken::new();
    let mut ui = attached_ui(&remote, &cancel).await;
    status(&mut ui);
    let task = |status| otto_runtime::subagent::tasks::Task {
        id: "t1".into(),
        status,
        ..Default::default()
    };
    let snapshot = |tasks| Snapshot {
        info: None,
        tasks: Some(tasks),
        history: None,
        stream: None,
        done: None,
        row: None,
    };
    ui.commit_snapshot(snapshot(vec![task(
        otto_runtime::subagent::tasks::TaskStatus::Running,
    )]));
    assert!(status(&mut ui).contains("state=working:id=subagents:app=otto"));
    ui.commit_snapshot(snapshot(vec![task(
        otto_runtime::subagent::tasks::TaskStatus::Succeeded,
    )]));
    assert_eq!(status(&mut ui), "\x1b]7501;state=clear:id=subagents\x1b\\");
}

#[test]
fn an_interrupted_turn_is_reported_as_failed() {
    use otto_platform::program_status::Completion;
    assert_eq!(frames::turn_completion("interrupted"), Completion::Failed);
    assert_eq!(frames::turn_completion("error"), Completion::Failed);
    assert_eq!(frames::turn_completion("canceled"), Completion::Canceled);
    assert_eq!(frames::turn_completion("ok"), Completion::Succeeded);
}
