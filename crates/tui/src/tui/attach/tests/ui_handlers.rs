//! The attached UI's handlers for frames, status rows, actions and
//! transport results, driven directly against an in-process router.

use super::*;
use axum::response::IntoResponse;

/// Serves the session `s1`, records every request path, and answers
/// `POST /approvals/message` with `approval_reply`.
#[derive(Clone, Default)]
struct Server {
    requests: Arc<Mutex<Vec<String>>>,
    approval_reply: Arc<Mutex<serde_json::Value>>,
}

impl Server {
    fn remote(&self) -> Remote {
        let server = self.clone();
        let router = axum::Router::new().fallback(move |uri: axum::http::Uri| {
            let server = server.clone();
            async move {
                let path = uri.path().to_string();
                server.requests.lock().unwrap().push(path.clone());
                let events = || {
                    axum::response::Response::builder()
                        .header("content-type", "text/event-stream")
                        .header("Otto-Turn-Id", "accepted-turn")
                        .body(axum::body::Body::empty())
                        .unwrap()
                };
                match path.as_str() {
                    "/v1/sessions/s1" => {
                        axum::Json(serde_json::json!({"id": "s1", "workspace": "/work"}))
                            .into_response()
                    }
                    "/v1/sessions/s1/tasks" => {
                        axum::Json(serde_json::json!({"tasks": []})).into_response()
                    }
                    "/v1/sessions/s1/history" => axum::Json(serde_json::json!([])).into_response(),
                    "/v1/sessions/s1/approvals/message" => {
                        axum::Json(server.approval_reply.lock().unwrap().clone()).into_response()
                    }
                    "/v1/sessions/s1/turns" | "/v1/sessions/s1/turns/t1/events" => events(),
                    _ => axum::http::StatusCode::NOT_FOUND.into_response(),
                }
            }
        });
        Remote::for_client(Client::in_process(router), "s1")
    }

    fn paths(&self) -> Vec<String> {
        self.requests.lock().unwrap().clone()
    }
}

/// A transport call that never settles; the tests hand its result to
/// `on_transport` themselves.
fn never<'a>() -> TransportCall<'a> {
    Box::pin(std::future::pending())
}

async fn follow_t1(ui: &mut Ui<'_>, remote: &Remote) {
    let stream = remote
        .client
        .turn_events("s1", "t1", None)
        .await
        .expect("turn events");
    ui.adopt_stream(stream);
}

async fn settle(ui: &mut Ui<'_>) {
    let result = tokio::time::timeout(
        Duration::from_secs(5),
        ui.transport
            .pending_mut()
            .expect("request owned")
            .call
            .as_mut(),
    )
    .await
    .expect("request settles");
    ui.on_transport(result);
}

fn turn_end(status: &str, error: &str) -> WireEvent {
    WireEvent {
        event_type: TURN_END.into(),
        status: status.into(),
        error: error.into(),
        ..WireEvent::default()
    }
}

fn system_lines(ui: &Ui<'_>) -> Vec<String> {
    ui.app
        .entries
        .iter()
        .map(|entry| entry.raw.clone())
        .collect()
}

fn http_error(code: &str) -> Error {
    Error::Http {
        status: 409,
        code: code.into(),
        message: "synthetic conflict".into(),
    }
}

fn other_row() -> StatusRow {
    StatusRow {
        id: "s2".into(),
        turn: Some("ok".into()),
        turn_id: Some("t-other".into()),
        ..StatusRow::default()
    }
}

#[test]
fn finishing_a_turn_forgets_it_and_clears_only_its_running_mark() {
    let remote = Remote::offline(Vec::new());
    {
        let mut state = remote.state();
        state.own = vec!["t1".into(), "t2".into()];
        state.running = Some("t1".into());
    }
    remote.finish("t1");
    assert_eq!(remote.own(), ["t2"]);
    assert_eq!(remote.state().running, None);

    remote.state().running = Some("t2".into());
    remote.finish("t3");
    assert_eq!(remote.own(), ["t2"]);
    assert_eq!(remote.state().running.as_deref(), Some("t2"));
}

#[tokio::test]
async fn a_connected_state_lends_its_status_stream() {
    let router = axum::Router::new().fallback(|| async {
        axum::response::Response::builder()
            .header("content-type", "text/event-stream")
            .body(axum::body::Body::from("data: {\"sessions\":[]}\n\n"))
            .unwrap()
    });
    let mut connection =
        ConnectionState::Connected(Client::in_process(router).status().await.unwrap());
    let status = connection
        .status_mut()
        .expect("a connected state has a status stream");
    assert_eq!(status.next().await.expect("snapshot"), Some(Vec::new()));
    assert!(ConnectionState::Disconnected.status_mut().is_none());
}

#[tokio::test]
async fn a_cancel_in_flight_absorbs_a_repeated_cancel() {
    let remote = Remote::offline(Vec::new());
    let cancel = CancellationToken::new();
    let mut ui = attached_ui(&remote, &cancel).await;
    ui.start_cancel(never());
    assert!(ui.transport.defer_cancel());
    assert!(matches!(ui.transport, TransportState::Canceling(_)));
    ui.transport = TransportState::Idle;
    assert!(!ui.transport.defer_cancel());
}

#[tokio::test]
async fn reconnect_starts_nothing_while_connected() {
    let remote = Remote::offline(Vec::new());
    let cancel = CancellationToken::new();
    let mut ui = attached_ui(&remote, &cancel).await;
    ui.reconnect();
    assert!(ui.transport.is_idle());
    ui.connection = ConnectionState::Disconnected;
    ui.reconnect();
    assert!(matches!(ui.transport, TransportState::Reconnecting(_)));
}

#[tokio::test]
async fn sync_reads_nothing_while_disconnected() {
    let remote = Server::default().remote();
    let cancel = CancellationToken::new();
    let mut ui = attached_ui(&remote, &cancel).await;
    ui.connection = ConnectionState::Disconnected;
    ui.needs_sync = true;
    ui.sync();
    assert!(ui.transport.is_idle());
}

#[tokio::test]
async fn sync_reads_only_when_the_session_row_changed() {
    let remote = Server::default().remote();
    let cancel = CancellationToken::new();
    let mut ui = attached_ui(&remote, &cancel).await;
    ui.rows = vec![row(Some("ok"), None)];
    ui.sync();
    assert!(
        matches!(ui.transport, TransportState::Reading(_)),
        "a new row starts a read"
    );

    ui.transport = TransportState::Idle;
    ui.last_row = Some(row(Some("ok"), None));
    ui.sync();
    assert!(ui.transport.is_idle(), "an unchanged row starts no read");
}

#[tokio::test]
async fn a_sync_without_a_finished_turn_does_not_reload_the_history() {
    let server = Server::default();
    let remote = server.remote();
    let cancel = CancellationToken::new();
    let mut ui = attached_ui(&remote, &cancel).await;
    ui.fresh = false;
    ui.needs_sync = true;
    ui.sync();
    settle(&mut ui).await;
    let mut paths = server.paths();
    paths.sort();
    assert_eq!(paths, ["/v1/sessions/s1", "/v1/sessions/s1/tasks"]);
}

/// A failed read records the session's row as synced, so the same row does
/// not start the read again; the other session's row is ignored.
#[tokio::test]
async fn a_failed_read_records_the_row_of_its_session() {
    let remote = Server::default().remote();
    let cancel = CancellationToken::new();
    let mut ui = attached_ui(&remote, &cancel).await;
    ui.rows = vec![other_row(), row(Some("ok"), Some("t9"))];
    ui.start_read(never());
    ui.on_transport(Err(http_error("unavailable")));
    assert_eq!(ui.last_row, Some(row(Some("ok"), Some("t9"))));
    assert_eq!(ui.last_done.as_deref(), Some("t9"));
    assert_eq!(
        system_lines(&ui).last().map(String::as_str),
        Some("serve: HTTP 409 unavailable: synthetic conflict")
    );
}

#[tokio::test]
async fn a_failed_send_does_not_record_a_row() {
    let remote = Server::default().remote();
    let cancel = CancellationToken::new();
    let mut ui = attached_ui(&remote, &cancel).await;
    ui.rows = vec![other_row(), row(Some("ok"), Some("t9"))];
    ui.start_send(never());
    ui.on_transport(Err(http_error("unavailable")));
    assert_eq!(ui.last_row, None);
    assert_eq!(ui.last_done, None);
}

/// A failed send ends the busy state only when no followed turn or
/// compaction still owns it.
#[tokio::test]
async fn a_failed_send_keeps_a_followed_turn_running() {
    let remote = Server::default().remote();
    let cancel = CancellationToken::new();
    let mut ui = attached_ui(&remote, &cancel).await;
    follow_t1(&mut ui, &remote).await;
    assert!(ui.app.busy());
    ui.start_send(never());
    ui.on_transport(Err(http_error("unavailable")));
    assert!(ui.app.busy(), "the followed turn still runs");

    ui.followed = None;
    ui.start_send(never());
    ui.on_transport(Err(http_error("unavailable")));
    assert!(!ui.app.busy(), "nothing else owns the busy state");
}

#[tokio::test]
async fn a_sync_snapshot_of_the_same_session_and_transcript_is_committed() {
    let remote = Server::default().remote();
    let cancel = CancellationToken::new();
    let mut ui = attached_ui(&remote, &cancel).await;
    let history = vec![Message {
        role: otto_core::model::Role::User,
        blocks: vec![otto_core::model::Block {
            block_type: otto_core::model::BlockType::Text,
            text: "hello".into(),
            ..otto_core::model::Block::default()
        }],
        ..Message::default()
    }];
    let snapshot = || Snapshot {
        info: Some(Info {
            session_id: "s1".into(),
            workspace: "/work".into(),
            ..Info::default()
        }),
        tasks: None,
        history: Some(history.clone()),
        stream: None,
        done: None,
        row: None,
    };
    ui.start_read(never());
    ui.on_transport(Ok(TransportResult::Sync(snapshot())));
    assert!(!ui.needs_sync);
    assert_eq!(remote.history(), history);

    remote.state().history.clear();
    ui.start_read(never());
    ui.transcript = ui.transcript.wrapping_add(1);
    ui.on_transport(Ok(TransportResult::Sync(snapshot())));
    assert!(
        ui.needs_sync,
        "a transcript change during the read discards it"
    );
    assert!(remote.history().is_empty());
}

#[tokio::test]
async fn a_reconnect_snapshot_without_tasks_is_not_adopted() {
    let remote = Server::default().remote();
    let cancel = CancellationToken::new();
    let mut ui = attached_ui(&remote, &cancel).await;
    ui.connection = ConnectionState::Disconnected;
    ui.start_reconnect(never());
    let snapshot = Snapshot {
        info: Some(Info {
            session_id: "s1".into(),
            ..Info::default()
        }),
        tasks: None,
        history: Some(Vec::new()),
        stream: None,
        done: None,
        row: None,
    };
    ui.on_transport(Ok(TransportResult::Reconnect {
        snapshot,
        status: test_status().await,
    }));
    assert!(!ui.connection.is_connected());
    assert!(ui.needs_sync);
}

/// A prompt answered without a turn (an approval reply) ends the busy
/// state only when no followed turn or compaction owns it.
#[tokio::test]
async fn a_prompt_without_a_turn_keeps_a_followed_turn_running() {
    let remote = Server::default().remote();
    let cancel = CancellationToken::new();
    let mut ui = attached_ui(&remote, &cancel).await;
    follow_t1(&mut ui, &remote).await;
    let reply = || TransportResult::Prompt {
        image_draft: None,
        reply: Some("Approved a1".into()),
        stream: None,
    };
    ui.start_send(never());
    ui.on_transport(Ok(reply()));
    assert!(ui.app.busy(), "the followed turn still runs");

    ui.followed = None;
    ui.start_send(never());
    ui.on_transport(Ok(reply()));
    assert!(!ui.app.busy());
}

#[tokio::test]
async fn input_that_adds_no_entry_leaves_the_transcript_generation() {
    let remote = Remote::offline(Vec::new());
    let cancel = CancellationToken::new();
    let mut ui = attached_ui(&remote, &cancel).await;
    let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(80, 24)).unwrap();
    ui.on_input(&mut terminal, TuiEvent::Paste("draft".into()))
        .await
        .unwrap();
    assert_eq!(ui.transcript, 0);
    assert_eq!(ui.app.composer.input.iter().collect::<String>(), "draft");
}

#[tokio::test]
async fn a_turn_end_frame_ends_the_followed_turn() {
    let remote = Server::default().remote();
    let cancel = CancellationToken::new();
    let mut ui = attached_ui(&remote, &cancel).await;
    remote.state().own.push("t1".into());
    follow_t1(&mut ui, &remote).await;
    ui.on_frame(Ok(Some(turn_end("ok", ""))));
    assert!(ui.followed.is_none());
    assert_eq!(ui.last_done.as_deref(), Some("t1"));
    assert!(ui.needs_sync);
    assert!(!ui.app.busy());
    assert!(remote.own().is_empty());
    assert_eq!(remote.state().running, None);
}

#[tokio::test]
async fn canceled_and_interrupted_turn_ends_print_their_notice() {
    for (status, notice) in [
        ("canceled", "turn canceled"),
        (
            otto_events::TURN_END_INTERRUPTED,
            "turn interrupted: otto serve stopped before the turn ended",
        ),
    ] {
        let remote = Server::default().remote();
        let cancel = CancellationToken::new();
        let mut ui = attached_ui(&remote, &cancel).await;
        follow_t1(&mut ui, &remote).await;
        ui.on_frame(Ok(Some(turn_end(status, ""))));
        assert_eq!(system_lines(&ui), [notice], "{status}");
    }
}

/// An `error` turn end reports its error unless an `agent_error` frame
/// already showed it; an empty error reads "turn failed".
#[tokio::test]
async fn an_error_turn_end_reports_the_error_once() {
    for (rendered, error, want) in [
        (false, "provider failed", vec!["provider failed"]),
        (false, "", vec!["turn failed"]),
        (true, "provider failed", vec![]),
    ] {
        let remote = Server::default().remote();
        let cancel = CancellationToken::new();
        let mut ui = attached_ui(&remote, &cancel).await;
        follow_t1(&mut ui, &remote).await;
        ui.followed.as_mut().unwrap().error_rendered = rendered;
        ui.on_frame(Ok(Some(turn_end("error", error))));
        assert_eq!(
            system_lines(&ui),
            want,
            "rendered={rendered} error={error:?}"
        );
    }
}

#[tokio::test]
async fn a_status_snapshot_replaces_the_rows() {
    let remote = Remote::offline(Vec::new());
    let cancel = CancellationToken::new();
    let mut ui = attached_ui(&remote, &cancel).await;
    ui.on_status(Ok(Some(vec![row(Some("running"), Some("t1"))])));
    assert_eq!(ui.rows, [row(Some("running"), Some("t1"))]);
    assert!(ui.connection.is_connected());
}

#[tokio::test]
async fn an_image_prompt_during_a_turn_is_refused() {
    let remote = Remote::offline(Vec::new());
    let cancel = CancellationToken::new();
    let mut ui = attached_ui(&remote, &cancel).await;
    ui.app.start_turn();
    ui.app.queue_action(Action::ImagePrompt);
    assert!(!ui.run_actions());
    assert_eq!(
        system_lines(&ui),
        ["Image prompt not sent; retry when idle."]
    );
}

#[tokio::test]
async fn a_prompt_during_a_compaction_does_not_start_another_turn() {
    let remote = Server::default().remote();
    let cancel = CancellationToken::new();
    let mut ui = attached_ui(&remote, &cancel).await;
    ui.compacting = Some(Box::pin(std::future::pending()));
    ui.app.queue_action(Action::Prompt("next".into()));
    assert!(!ui.run_actions());
    assert!(ui.transport.is_owned(), "the prompt is sent");
    assert!(!ui.app.busy(), "the compaction owns the busy state");
}

/// A typed prompt is offered to the approval controls first; an explicitly
/// queued prompt goes straight to `POST /turns`.
#[tokio::test]
async fn only_a_typed_prompt_is_offered_to_the_approval_controls() {
    for (action, want) in [
        (
            Action::Prompt("go".into()),
            vec!["/v1/sessions/s1/approvals/message", "/v1/sessions/s1/turns"],
        ),
        (
            Action::QueuedPrompt("go".into()),
            vec!["/v1/sessions/s1/turns"],
        ),
    ] {
        let server = Server::default();
        let remote = server.remote();
        let cancel = CancellationToken::new();
        let mut ui = attached_ui(&remote, &cancel).await;
        ui.app.queue_action(action);
        assert!(!ui.run_actions());
        settle(&mut ui).await;
        assert_eq!(server.paths(), want);
    }
}

/// An approval control reply that queued nothing ends the send; one that
/// queued the line starts the turn.
#[tokio::test]
async fn an_approval_reply_starts_a_turn_only_when_it_queued_the_line() {
    for (queued, want) in [
        (false, vec!["/v1/sessions/s1/approvals/message"]),
        (
            true,
            vec!["/v1/sessions/s1/approvals/message", "/v1/sessions/s1/turns"],
        ),
    ] {
        let server = Server::default();
        *server.approval_reply.lock().unwrap() =
            serde_json::json!({"text": "Approved a1", "queued": queued});
        let remote = server.remote();
        let cancel = CancellationToken::new();
        let mut ui = attached_ui(&remote, &cancel).await;
        ui.app.queue_action(Action::Prompt("/approve a1".into()));
        assert!(!ui.run_actions());
        settle(&mut ui).await;
        assert_eq!(server.paths(), want, "queued={queued}");
        assert_eq!(system_lines(&ui), ["Approved a1"], "queued={queued}");
    }
}
