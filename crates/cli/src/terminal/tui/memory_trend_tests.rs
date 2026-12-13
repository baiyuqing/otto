use super::*;

#[test]
fn ring_is_bounded_and_schema_has_only_numeric_samples() {
    let mut trend = MemoryTrend::default();
    for n in 0..140 {
        trend.push(Some(1024 + n), n as usize, None);
    }
    let json: serde_json::Value = serde_json::from_str(&trend.json().unwrap()).unwrap();
    assert_eq!(json["schema_version"], 1);
    assert_eq!(json["completed_turns"], 140);
    assert_eq!(json["samples"].as_array().unwrap().len(), CAPACITY);
    assert_eq!(json["samples"][0]["completed_turn"], 13);
    assert_eq!(json["samples"][127]["completed_turn"], 140);
    for sample in json["samples"].as_array().unwrap() {
        assert_eq!(sample.as_object().unwrap().len(), 5);
        assert!(
            sample
                .as_object()
                .unwrap()
                .values()
                .all(|v| v.is_number() || v.is_null())
        );
    }
}

#[test]
fn empty_snapshot_and_unavailable_metrics_are_truthful() {
    let mut trend = MemoryTrend::default();
    assert!(trend.display("").unwrap().contains("No completed turns"));
    trend.push(None, 7, None);
    let json: serde_json::Value = serde_json::from_str(&trend.json().unwrap()).unwrap();
    assert!(json["samples"][0]["rss_bytes"].is_null());
    assert!(json["samples"][0]["outstanding_subagent_tasks"].is_null());
    assert_eq!(json["samples"][0]["history_entries"], 7);
    assert!(trend.display("").unwrap().contains("NOT heap bytes"));
}

#[test]
fn json_export_is_readable_private_replaced_and_removed_on_exit() {
    let mut trend = MemoryTrend::default();
    trend.push(Some(4096), 3, Some(2));
    trend.display("json").unwrap();
    let path = trend.export.as_ref().unwrap().path().to_owned();
    let bytes = std::fs::read(&path).unwrap();
    let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(json["samples"][0]["outstanding_subagent_tasks"], 2);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    trend.display("json").unwrap();
    assert!(!path.exists());
    let path = trend.export.as_ref().unwrap().path().to_owned();
    drop(trend);
    assert!(!path.exists());
}

#[test]
fn arbitrary_paths_and_unknown_arguments_are_rejected() {
    let mut trend = MemoryTrend::default();
    for arg in ["json /tmp/output", "../output", "csv", "json extra"] {
        assert!(trend.display(arg).unwrap_err().contains("Usage:"));
    }
    assert!(trend.export.is_none());
}

#[tokio::test]
async fn memory_trend_sampling_belongs_to_execution_not_ui_state() {
    use super::super::{
        app::{App, Backend},
        turns::{drive_local_turn, drive_turn},
    };
    use ratatui::{Terminal, backend::TestBackend};
    use tokio::sync::mpsc;
    use tokio_util::sync::CancellationToken;

    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let controller =
        otto_application::fixtures::controller(workspace.path(), sessions.path()).await;
    let backend = Backend::Local(&controller);
    let mut app = App::new(&backend);
    let mut terminal = Terminal::new(TestBackend::new(120, 24)).unwrap();
    let (_keys, mut keys) = mpsc::channel(1);
    let cancel = CancellationToken::new();

    // A stale presentation state must not turn an authentication operation into
    // an agent execution, even if its future fails before emitting any events.
    app.start_turn();
    let (_sender, mut events) = mpsc::unbounded_channel();
    let result = drive_turn(
        &mut app,
        &mut terminal,
        &mut keys,
        &mut events,
        &cancel,
        &backend,
        async { Err::<(), _>("startup") },
        |_, _| {},
    )
    .await;
    assert_eq!(result, Err("startup"));
    assert_eq!(app.memory_trend.completed, 0);

    for (index, outcome) in [Ok(()), Err("startup"), Err("cancelled")]
        .into_iter()
        .enumerate()
    {
        let turn = cancel.child_token();
        if outcome == Err("cancelled") {
            turn.cancel();
        }
        let (sender, mut events) = mpsc::unbounded_channel();
        sender
            .send(super::super::WireEvent {
                event_type: "frontend_notice".into(),
                text: "last event".into(),
                ..Default::default()
            })
            .unwrap();
        // No start_turn prerequisite: eligibility is owned by this execution.
        // A presentation transition while draining cannot revoke that ownership.
        let result = drive_local_turn(
            &mut app,
            &mut terminal,
            &mut keys,
            &mut events,
            &turn,
            &controller,
            async { outcome },
            |app, event| {
                app.start_operation("authentication");
                app.push_system(event.text.clone());
            },
        )
        .await;
        assert_eq!(result, outcome);
        assert_eq!(app.memory_trend.completed, index as u64 + 1);
        let json: serde_json::Value =
            serde_json::from_str(&app.memory_trend.json().unwrap()).unwrap();
        assert_eq!(json["samples"][index]["history_entries"], app.entries.len());

        // Duplicate/trailing wire events in another operation do not resample.
        drive_turn(
            &mut app,
            &mut terminal,
            &mut keys,
            &mut events,
            &cancel,
            &backend,
            async { Ok::<(), ()>(()) },
            |_, _| {},
        )
        .await
        .unwrap();
        app.end_turn();
        app.end_turn();
        assert_eq!(app.memory_trend.completed, index as u64 + 1);
    }
}

#[tokio::test]
async fn memory_trend_empty_wake_does_not_start_an_execution() {
    use super::super::{
        app::{App, Backend},
        operations::run_wake,
    };
    use ratatui::{Terminal, backend::TestBackend};
    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let controller =
        otto_application::fixtures::controller(workspace.path(), sessions.path()).await;
    let mut app = App::new(&Backend::Local(&controller));
    let mut terminal = Terminal::new(TestBackend::new(120, 24)).unwrap();
    let (_keys, mut keys) = tokio::sync::mpsc::channel(1);
    run_wake(
        &mut app,
        &mut terminal,
        &mut keys,
        &controller,
        &tokio_util::sync::CancellationToken::new(),
    )
    .await
    .unwrap();
    assert_eq!(app.memory_trend.completed, 0);
}

#[tokio::test]
async fn memory_trend_local_turn_and_command_export_smoke() {
    use super::super::{
        app::{App, Backend},
        turns::{drive_local_turn, drive_turn},
    };
    use ratatui::{Terminal, backend::TestBackend};
    use tokio_util::sync::CancellationToken;
    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let controller =
        otto_application::fixtures::controller(workspace.path(), sessions.path()).await;
    let backend = Backend::Local(&controller);
    let mut app = App::new(&backend);
    app.start_turn();
    let mut terminal = Terminal::new(TestBackend::new(120, 24)).unwrap();
    let (_keys, mut keys) = tokio::sync::mpsc::channel(1);
    let (_events, mut events) = tokio::sync::mpsc::unbounded_channel();
    let cancel = CancellationToken::new();
    drive_local_turn(
        &mut app,
        &mut terminal,
        &mut keys,
        &mut events,
        &cancel,
        &controller,
        async { Ok::<_, ()>(()) },
        |_, _| {},
    )
    .await
    .unwrap();
    assert_eq!(app.memory_trend.completed, 1);
    app.start_operation("authentication");
    drive_turn(
        &mut app,
        &mut terminal,
        &mut keys,
        &mut events,
        &cancel,
        &backend,
        async { Ok::<_, ()>(()) },
        |_, _| {},
    )
    .await
    .unwrap();
    assert_eq!(
        app.memory_trend.completed, 1,
        "authentication is not an agent turn"
    );
    assert!(
        app.dispatch_line("/memory-trend", &backend, &cancel)
            .is_none()
    );
    assert!(
        app.dispatch_line("/memory-trend json", &backend, &cancel)
            .is_none()
    );
    let file = app
        .memory_trend
        .export
        .as_ref()
        .expect("command must create export");
    let json: serde_json::Value =
        serde_json::from_slice(&std::fs::read(file.path()).unwrap()).unwrap();
    assert_eq!(json["completed_turns"], 1);
    assert_eq!(json["samples"][0]["history_entries"], app.entries.len());
    assert!(json["samples"][0]["rss_bytes"].as_u64().unwrap() > 0);
}

#[test]
fn rss_smoke_reads_current_process_when_supported() {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    assert!(rss_bytes().is_some_and(|n| n > 0));
}
