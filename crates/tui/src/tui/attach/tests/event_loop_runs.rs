//! `run_loop` against an in-process router and a `TestBackend` terminal, and
//! the exit status of the public entry points when serve is unreachable.
//! No delivery is ever sent, so the loop writes nothing to the real stdout.

use super::*;
use axum::response::IntoResponse;
use tokio::io::{AsyncWriteExt, DuplexStream};

/// Holds requests until `release`; once released, later requests pass.
#[derive(Clone)]
struct Gate {
    started: Arc<tokio::sync::Notify>,
    open: Arc<tokio::sync::watch::Sender<bool>>,
}

impl Gate {
    fn new(open: bool) -> Self {
        Self {
            started: Arc::new(tokio::sync::Notify::new()),
            open: Arc::new(tokio::sync::watch::channel(open).0),
        }
    }

    async fn hold(&self) {
        self.started.notify_one();
        let _ = self.open.subscribe().wait_for(|open| *open).await;
    }

    async fn reached(&self) {
        tokio::time::timeout(Duration::from_secs(10), self.started.notified())
            .await
            .expect("the request reaches the router");
    }

    fn release(&self) {
        self.open.send_replace(true);
    }
}

/// Serves the session `s1`. The first `GET /v1/status` and the first turn
/// event stream read from duplex pipes the test writes; a later status
/// request signals `restatus` and never answers. `GET /v1/approvals` waits
/// for `approvals` and answers 404, history waits for `history`. The
/// steering read answers `[]` only with `answer_steering`; while it is
/// unanswered the App sends no approval read. Other paths never answer.
#[derive(Clone)]
struct LoopServer {
    requests: Arc<Mutex<Vec<String>>>,
    status: Arc<Mutex<Option<DuplexStream>>>,
    events: Arc<Mutex<Option<DuplexStream>>>,
    restatus: Arc<tokio::sync::Notify>,
    history: Gate,
    approvals: Gate,
    answer_steering: bool,
}

fn event_stream(reader: DuplexStream) -> axum::response::Response {
    axum::response::Response::builder()
        .header("content-type", "text/event-stream")
        .body(axum::body::Body::from_stream(
            tokio_util::io::ReaderStream::new(reader),
        ))
        .unwrap()
}

impl LoopServer {
    fn new(
        status: DuplexStream,
        events: Option<DuplexStream>,
        history: Gate,
        approvals: Gate,
    ) -> Self {
        Self {
            requests: Arc::default(),
            status: Arc::new(Mutex::new(Some(status))),
            events: Arc::new(Mutex::new(events)),
            restatus: Arc::new(tokio::sync::Notify::new()),
            history,
            approvals,
            answer_steering: false,
        }
    }

    fn remote(&self) -> Arc<Remote> {
        let server = self.clone();
        let router = axum::Router::new().fallback(move |uri: axum::http::Uri| {
            let server = server.clone();
            async move {
                let path = uri.path().to_string();
                server.requests.lock().unwrap().push(path.clone());
                match path.as_str() {
                    "/v1/status" => {
                        let reader = server.status.lock().unwrap().take();
                        match reader {
                            Some(reader) => return event_stream(reader),
                            None => server.restatus.notify_one(),
                        }
                    }
                    "/v1/sessions/s1" => {
                        return axum::Json(serde_json::json!({"id": "s1", "workspace": "/work"}))
                            .into_response();
                    }
                    "/v1/sessions/s1/tasks" => {
                        return axum::Json(serde_json::json!({"tasks": []})).into_response();
                    }
                    "/v1/sessions/s1/history" => {
                        server.history.hold().await;
                        return axum::Json(serde_json::json!([])).into_response();
                    }
                    "/v1/sessions/s1/turns/t1/events" => {
                        let reader = server.events.lock().unwrap().take();
                        if let Some(reader) = reader {
                            return event_stream(reader);
                        }
                    }
                    "/v1/sessions/s1/tasks/steer" if server.answer_steering => {
                        return axum::Json(serde_json::json!([])).into_response();
                    }
                    "/v1/approvals" => {
                        server.approvals.hold().await;
                        return axum::http::StatusCode::NOT_FOUND.into_response();
                    }
                    _ => {}
                }
                std::future::pending::<axum::response::Response>().await
            }
        });
        Arc::new(Remote::for_client(Client::in_process(router), "s1"))
    }

    fn count(&self, path: &str) -> usize {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .filter(|seen| *seen == path)
            .count()
    }
}

const RUNNING_T1: &[u8] =
    b"data: {\"sessions\":[{\"id\":\"s1\",\"turn\":\"running\",\"turn_id\":\"t1\"}]}\n\n";

/// Runs the loop beside `driver`, which must cancel `cancel` when done.
async fn run_beside(
    remote: &Arc<Remote>,
    terminal: &mut Terminal<ratatui::backend::TestBackend>,
    cancel: &CancellationToken,
    driver: impl Future<Output = ()>,
) -> Result<(), ReplError> {
    let status = remote.client.status().await.expect("status stream");
    let (_keys_tx, mut keys) = mpsc::channel(1);
    let (_deliver_tx, mut deliveries) = mpsc::channel(1);
    let bindings = crate::tui::observer::bindings::Bindings::parse(&Default::default())
        .expect("default bindings");
    let (result, ()) = tokio::join!(
        run_loop(
            terminal,
            remote,
            status,
            cancel,
            &mut keys,
            &mut deliveries,
            bindings
        ),
        driver
    );
    result
}

fn screen(terminal: &Terminal<ratatui::backend::TestBackend>) -> String {
    let buffer = terminal.backend().buffer();
    let area = buffer.area;
    (0..area.height)
        .map(|y| {
            (0..area.width)
                .filter_map(|x| buffer.cell((x, y)))
                .map(|cell| cell.symbol())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The status stream closing is drawn at once; the loop then retries
/// `GET /v1/status` and ends with `Cancelled` when the token is cancelled.
#[tokio::test]
async fn a_closed_status_stream_is_drawn_and_cancel_ends_the_loop() {
    let (mut writer, reader) = tokio::io::duplex(4096);
    let server = LoopServer::new(reader, None, Gate::new(true), Gate::new(false));
    let remote = server.remote();
    writer
        .write_all(b"data: {\"sessions\":[]}\n\n")
        .await
        .unwrap();
    drop(writer);
    let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(100, 30)).unwrap();
    let cancel = CancellationToken::new();
    let driver = async {
        let retried =
            tokio::time::timeout(Duration::from_secs(10), server.restatus.notified()).await;
        cancel.cancel();
        retried.expect("the loop retries GET /v1/status after the stream closed");
    };

    let result = run_beside(&remote, &mut terminal, &cancel, driver).await;

    assert!(matches!(result, Err(ReplError::Cancelled)), "{result:?}");
    let screen = screen(&terminal);
    assert!(screen.contains(DISCONNECTED), "{screen}");
}

/// While a turn is followed, the two-second feature tick reloads the
/// session metadata again.
#[tokio::test(start_paused = true)]
async fn the_feature_tick_reloads_the_metadata_of_a_followed_turn() {
    let (mut status_writer, status_reader) = tokio::io::duplex(4096);
    let (_events_writer, events_reader) = tokio::io::duplex(64);
    let server = LoopServer::new(
        status_reader,
        Some(events_reader),
        Gate::new(true),
        Gate::new(false),
    );
    let remote = server.remote();
    status_writer.write_all(RUNNING_T1).await.unwrap();
    let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(100, 30)).unwrap();
    let cancel = CancellationToken::new();
    let driver = async {
        let reloaded = tokio::time::timeout(Duration::from_secs(30), async {
            while server.count("/v1/sessions/s1") < 2 {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await;
        cancel.cancel();
        reloaded.expect("a second metadata read after the feature tick");
    };

    let result = run_beside(&remote, &mut terminal, &cancel, driver).await;

    assert!(matches!(result, Err(ReplError::Cancelled)), "{result:?}");
    assert_eq!(server.count("/v1/sessions/s1/turns/t1/events"), 1);
}

/// An approval snapshot read that settles while the follow read is in
/// flight neither discards that read nor changes the transcript generation,
/// so the turn is followed with exactly one history and one event request.
#[tokio::test(start_paused = true)]
async fn a_read_completion_during_a_follow_read_keeps_that_read() {
    let (mut status_writer, status_reader) = tokio::io::duplex(4096);
    let (_events_writer, events_reader) = tokio::io::duplex(64);
    let mut server = LoopServer::new(
        status_reader,
        Some(events_reader),
        Gate::new(false),
        Gate::new(false),
    );
    server.answer_steering = true;
    let remote = server.remote();
    let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(100, 30)).unwrap();
    let cancel = CancellationToken::new();
    let driver = async {
        // The approval read waits only after the first steering read settled.
        server.approvals.reached().await;
        // The steering read started by the same tick settles before the
        // follow read starts, so no mutation completion discards it.
        tokio::time::sleep(Duration::from_millis(100)).await;
        status_writer.write_all(RUNNING_T1).await.unwrap();
        server.history.reached().await;
        server.approvals.release();
        // The paused clock advances only after the loop handled the completion.
        tokio::time::sleep(Duration::from_millis(100)).await;
        server.history.release();
        tokio::time::sleep(Duration::from_secs(1)).await;
        cancel.cancel();
    };

    let result = run_beside(&remote, &mut terminal, &cancel, driver).await;

    assert!(matches!(result, Err(ReplError::Cancelled)), "{result:?}");
    assert_eq!(server.count("/v1/sessions/s1/history"), 1);
    assert_eq!(server.count("/v1/sessions/s1/turns/t1/events"), 1);
    assert!(
        server.count("/v1/approvals") >= 2,
        "the 500 ms approval tick kept running"
    );
}

/// Each public entry point reports an unreachable serve on stderr and exits
/// with status 1, before any terminal setup.
#[tokio::test]
async fn every_entry_point_reports_an_unreachable_serve_and_exits_one() {
    let dir = tempfile::tempdir().expect("tempdir");
    let socket = dir.path().join("missing.sock");
    let want = format!("otto serve is not reachable at {}: ", socket.display());
    let cancel = CancellationToken::new();
    let bindings = otto_config::ui::ObserverBindings::default();
    for entry in [
        "run",
        "run_with_observer_bindings",
        "run_with_client_settings",
    ] {
        let mut stderr = Vec::new();
        let code = match entry {
            "run" => run(&socket, "/work", Start::New, None, &cancel, &mut stderr).await,
            "run_with_observer_bindings" => {
                run_with_observer_bindings(
                    &socket,
                    "/work",
                    Start::New,
                    None,
                    &cancel,
                    &mut stderr,
                    &bindings,
                )
                .await
            }
            _ => {
                run_with_client_settings(
                    &socket,
                    "/work",
                    Start::New,
                    None,
                    &cancel,
                    &mut stderr,
                    &bindings,
                    None,
                )
                .await
            }
        };
        let text = String::from_utf8(stderr).expect("utf-8");
        assert_eq!(code, 1, "{entry}: {text}");
        assert!(text.starts_with(&want), "{entry}: {text}");
        assert_eq!(text.matches('\n').count(), 1, "{entry}: {text}");
    }
}

#[tokio::test]
async fn invalid_observer_bindings_exit_one_before_connecting() {
    let dir = tempfile::tempdir().expect("tempdir");
    let socket = dir.path().join("missing.sock");
    let bindings = otto_config::ui::ObserverBindings {
        toggle: String::new(),
        open: String::new(),
        back: String::new(),
    };
    let mut stderr = Vec::new();
    let code = run_with_observer_bindings(
        &socket,
        "/work",
        Start::New,
        None,
        &CancellationToken::new(),
        &mut stderr,
        &bindings,
    )
    .await;
    assert_eq!(code, 1);
    assert_eq!(
        String::from_utf8(stderr).unwrap(),
        "otto: ui.observer needs a toggle, or both open and back bindings; edit [ui.observer] in your config and restart\n"
    );
}
