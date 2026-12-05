//! Turn start, status, event stream and cancel routes.

use super::*;

#[derive(Debug, Deserialize)]
pub(super) struct StartTurnBody {
    #[serde(default)]
    client_source: Option<otto_core::model::InputSource>,
    #[serde(default)]
    text: String,
    #[serde(default)]
    stream: Option<bool>,
    #[serde(default)]
    image: Option<StartTurnImage>,
    /// Queue behind a running turn instead of answering 409 `turn_active`.
    #[serde(default)]
    queue: bool,
    /// Explicit follow-up intent, even if admitted while idle. No source authority.
    #[serde(default)]
    queued_input: bool,
    /// Per-turn chat channel context.
    #[serde(default)]
    channel: Option<Channel>,
    /// Where the turn came from: `terminal`, `web` or
    /// `chat:<platform>:<chat id>`. Absent means `web`.
    #[serde(default)]
    origin: Option<String>,
    /// The client's stable id for this input, so a retry is not run twice.
    #[serde(default)]
    input_id: Option<String>,
}

/// The `400` message for a malformed `input_id`.
pub const INVALID_INPUT_ID: &str =
    "input_id must be 1 to 128 ASCII letters, digits, '.', '_', ':' or '-'";

#[derive(Debug, Deserialize)]
pub(super) struct StartTurnImage {
    #[serde(default)]
    data: String,
    #[serde(default)]
    mime_type: String,
}

/// The client-supplied `X-Request-Id` header, sanitized; empty when absent
/// (the middleware's generated fallback is not read here).
pub(super) fn client_request_id(headers: &HeaderMap) -> String {
    headers
        .get("x-request-id")
        .map(|value| request_id(value.as_bytes()))
        .unwrap_or_default()
}

pub(super) async fn start_turn(
    State(server): State<Arc<Server>>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let Some(session) = server.lookup(&id) else {
        return not_found("session not found");
    };
    let request_id = client_request_id(&headers);
    // Unlike create and rename, the body is decoded unconditionally here, so an
    // empty body is a 400.
    let parsed: StartTurnBody = match serde_json::from_slice(&body) {
        Ok(parsed) => parsed,
        Err(_) => return bad_request("invalid JSON body"),
    };
    if parsed.text.trim().is_empty() && parsed.image.is_none() {
        return bad_request("text must not be empty");
    }
    let image = parsed
        .image
        .map(|image| Block::image(image.data, image.mime_type));
    if image
        .as_ref()
        .is_some_and(|image| image.validate().is_err())
    {
        return bad_request("image is invalid");
    }
    let origin = match parsed
        .origin
        .as_deref()
        .map(otto_session::origin::Origin::parse)
    {
        Some(Ok(origin)) => origin,
        Some(Err(message)) => return bad_request(&message),
        None => otto_session::origin::Origin::web(),
    };
    if let (Some(channel), Some(platform)) = (parsed.channel, origin.chat_platform()) {
        let expected = match channel {
            Channel::Telegram => "telegram",
        };
        if platform != expected {
            return bad_request("origin platform does not match channel");
        }
    }
    let stream = parsed.stream.unwrap_or(true);

    if parsed
        .input_id
        .as_deref()
        .is_some_and(|id| !otto_core::model::is_input_id(id))
    {
        return bad_request(INVALID_INPUT_ID);
    }
    let turn = match server.start_turn_with_provenance(
        &session,
        parsed.text,
        image,
        (parsed.channel, Some(origin)),
        parsed.queue,
        &request_id,
        parsed.input_id,
        Some({
            let mut provenance = otto_core::model::InputProvenance::remote(
                otto_core::model::InputTransport::Http,
                parsed.client_source,
            );
            if parsed.queued_input {
                provenance.delivery = otto_core::model::InputDelivery::Queued;
            }
            provenance
        }),
    ) {
        Ok(turn) => turn,
        Err(error) if error == DUPLICATE_INPUT => {
            return error_response(StatusCode::CONFLICT, "duplicate_input", DUPLICATE_INPUT);
        }
        Err(error) if error == TURN_ACTIVE => {
            return turn_active("a turn is already active for this session");
        }
        Err(error) if error == QUEUE_FULL => {
            return error_response(
                StatusCode::CONFLICT,
                "queue_full",
                "the turn queue for this session is full",
            );
        }
        Err(error) if error == PROMPT_NOT_PERSISTED => {
            return error_response(
                StatusCode::SERVICE_UNAVAILABLE,
                "input_not_persisted",
                PROMPT_NOT_PERSISTED,
            );
        }
        Err(error) if error == PROMPT_COMMIT_UNKNOWN => {
            return error_response(
                StatusCode::SERVICE_UNAVAILABLE,
                "input_commit_unknown",
                PROMPT_COMMIT_UNKNOWN,
            );
        }
        Err(error) => return internal_error(&server.log, &error),
    };

    let mut response = if stream {
        stream_sse(&server.metrics, EventSource::Live(Arc::clone(&turn)), 0)
    } else {
        wait_done(&turn).await;
        json_response(StatusCode::OK, &turn.summary())
    };
    if let Ok(value) = axum::http::HeaderValue::from_str(&turn.id) {
        response.headers_mut().insert(TURN_ID_HEADER, value);
    }
    response
}

/// Names the turn a `POST .../turns` response belongs to.
pub(super) const TURN_ID_HEADER: &str = "otto-turn-id";

/// Blocks until the turn is done, riding the same version broadcast the SSE
/// reader uses.
pub(super) async fn wait_done(turn: &Arc<Turn>) {
    let mut changed = turn.subscribe();
    while !turn.is_done() {
        if changed.changed().await.is_err() {
            return;
        }
    }
}

/// The turn named by the path, or the 404 message to answer with.
pub(super) fn resolve_turn(
    server: &Server,
    id: &str,
    turn_id: &str,
) -> Result<Arc<Turn>, &'static str> {
    let Some(session) = server.lookup(id) else {
        return Err("session not found");
    };
    session.find_turn(turn_id).ok_or("turn not found")
}

pub(super) async fn get_turn(
    State(server): State<Arc<Server>>,
    Path((id, turn_id)): Path<(String, String)>,
) -> Response {
    match resolve_turn(&server, &id, &turn_id) {
        Ok(turn) => json_response(StatusCode::OK, &turn.summary()),
        Err(message) => not_found(message),
    }
}

#[derive(Debug, Default, Deserialize)]
pub(super) struct EventsQuery {
    after: Option<String>,
}

/// The turn's events, from memory while the session holds the turn and from
/// the session's event log for an earlier turn whose segment is retained. An
/// earlier turn's stream is finite.
pub(super) async fn turn_events(
    State(server): State<Arc<Server>>,
    Path((id, turn_id)): Path<(String, String)>,
    Query(query): Query<EventsQuery>,
    headers: HeaderMap,
) -> Response {
    let Some(session) = server.lookup(&id) else {
        return not_found("session not found");
    };
    let source = match session.find_turn(&turn_id) {
        Some(turn) => EventSource::Live(turn),
        None => match logged_turn(&server, &session, &id, &turn_id).await {
            Some(logged) => EventSource::Logged(logged),
            None => return not_found("turn not found"),
        },
    };

    let after = match query.after.as_deref().filter(|value| !value.is_empty()) {
        Some(value) => match value.parse::<u64>() {
            Ok(n) => n.saturating_add(1),
            Err(_) => return bad_request("after must be a non-negative integer"),
        },
        None => headers
            .get("last-event-id")
            .and_then(|value| value.to_str().ok())
            .filter(|value| !value.is_empty())
            .and_then(|value| value.parse::<u64>().ok())
            .map(|n| n.saturating_add(1))
            .unwrap_or(0),
    };

    stream_sse(&server.metrics, source, after)
}

/// The turn `turn_id` when the session's event log retains its segment. The
/// id is checked before it reaches the log; a failure to open the log is
/// logged and answers like an unknown turn.
async fn logged_turn(
    server: &Server,
    session: &Arc<OpenSession>,
    session_id: &str,
    turn_id: &str,
) -> Option<LoggedTurn> {
    if !turn::is_turn_id(turn_id) {
        return None;
    }
    let events = Arc::clone(&session.events);
    let wanted = turn_id.to_string();
    let found = tokio::task::spawn_blocking(move || events.find_turn(&wanted)).await;
    let ids = vec![
        ("session_id", session_id.to_string()),
        ("turn_id", turn_id.to_string()),
    ];
    match found {
        Ok(Ok(Some(log))) => Some(LoggedTurn::new(
            log,
            turn_id.to_string(),
            Arc::clone(&server.log),
            ids,
        )),
        Ok(Ok(None)) => None,
        Ok(Err(error)) => {
            let mut fields = ids;
            fields.push(("error", error.to_string()));
            server.log.warn("event_log_open_failed", &fields);
            None
        }
        Err(_) => None,
    }
}

pub(super) async fn cancel_turn(
    State(server): State<Arc<Server>>,
    Path((id, turn_id)): Path<(String, String)>,
) -> Response {
    match resolve_turn(&server, &id, &turn_id) {
        Ok(turn) => {
            // A queued turn never ran: remove it and end it `canceled`. The
            // queue and the end happen under one lock so `start_next` cannot
            // pick it up in between.
            let removed = if let Some(session) = server.lookup(&id) {
                let mut state = session.lock();
                let location = state
                    .queue
                    .iter()
                    .position(|queued| queued.turn.id == turn.id)
                    .map(|position| (false, position))
                    .or_else(|| {
                        state
                            .restored
                            .iter()
                            .position(|queued| queued.turn.id == turn.id)
                            .map(|position| (true, position))
                    });
                if let Some((restored, position)) = location {
                    let input_id = if restored {
                        state.restored[position].input_id.clone()
                    } else {
                        state.queue[position].input_id.clone()
                    };
                    // Persist cancellation before removing the in-memory turn,
                    // otherwise a restart could run a turn already reported canceled.
                    if let (Some(input_id), Some(journal)) =
                        (input_id.as_deref(), session.ctrl.turn_queue())
                        && let Err(error) = journal.forget(input_id)
                    {
                        return queue_cancellation_error(&error);
                    }
                    if restored {
                        state.restored.remove(position);
                    } else {
                        state.queue.remove(position);
                    }
                    turn.finish(Some(String::new()), true);
                    true
                } else {
                    false
                }
            } else {
                false
            };
            if removed {
                server.bump_status();
            } else {
                turn.cancel();
            }
            Response::builder()
                .status(StatusCode::ACCEPTED)
                .body(Body::empty())
                .expect("static response")
        }
        Err(message) => not_found(message),
    }
}

fn queue_cancellation_error(error: &otto_core::mailbox::MailboxError) -> Response {
    queue_persist_error(
        error,
        "the queued turn cancellation could not be saved; the turn remains queued",
        "the queued turn cancellation save status is unknown; the turn remains queued",
    )
}

#[cfg(test)]
#[path = "tests/input_provenance_cases.rs"]
mod provenance_tests;
