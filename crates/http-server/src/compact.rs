//! `POST /v1/sessions/{id}/compact`.
//!
//! Refused with 409 `turn_active` while a turn or another compaction runs on
//! the same session; `super::Server::start_turn` refuses turns for the same
//! window.

use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::Response;
use otto_core::agent_error::AgentError;
use otto_serve_protocol::events::to_wire_compaction;
use serde::Deserialize;

use super::{Server, bad_request, error_response, json_response, not_found, turn_active};
use otto_application::app;

#[derive(Debug, Default, Deserialize)]
struct CompactBody {
    #[serde(default)]
    focus: String,
}

pub async fn handle(
    State(server): State<Arc<Server>>,
    Path(id): Path<String>,
    body: Bytes,
) -> Response {
    let Some(session) = server.lookup(&id) else {
        return not_found("session not found");
    };
    let parsed: CompactBody = if body.iter().all(u8::is_ascii_whitespace) {
        CompactBody::default()
    } else {
        match serde_json::from_slice(&body) {
            Ok(parsed) => parsed,
            Err(_) => return bad_request("invalid JSON body"),
        }
    };

    let cancel = server.cancel_token().child_token();
    let generation = {
        let mut state = session.lock();
        let Some(generation) = state.begin_compaction(cancel.clone()) else {
            return turn_active("a turn is already active for this session");
        };
        generation
    };

    // Runs in its own task so a dropped handler future (the client closed the
    // connection) still releases compaction ownership and starts the next queued turn.
    // axum gives a handler no disconnect signal, so the compaction itself is
    // cancelled only by shutdown.
    let result = {
        let (server, session) = (Arc::clone(&server), Arc::clone(&session));
        tokio::spawn(async move {
            let result = {
                let mut emit = |_event| {};
                session
                    .ctrl
                    .compact(&parsed.focus, &mut emit, &cancel)
                    .await
            };
            cancel.cancel();
            session.lock().finish_compaction(generation);
            server.start_next(&session);
            result
        })
        .await
    };
    let result = match result {
        Ok(result) => result,
        Err(error) => {
            let message = error.to_string();
            server.logger().error(
                "compaction_error",
                &[("session_id", id), ("error", message.clone())],
            );
            return error_response(StatusCode::CONFLICT, "compaction_failed", &message);
        }
    };

    match result {
        Ok(compaction) => {
            server.logger().info(
                "compaction_finished",
                &[
                    ("session_id", id),
                    ("noop", compaction.noop.to_string()),
                    (
                        "tokens_before",
                        compaction
                            .tokens_before
                            .map_or_else(|| "unknown".into(), |tokens| tokens.to_string()),
                    ),
                ],
            );
            json_response(StatusCode::OK, &to_wire_compaction(&compaction))
        }
        Err(AgentError::Other(message)) if message == app::PROMPT_ACTIVE => {
            turn_active("a turn is already active for this session")
        }
        // Client gone or server shutting down; nothing to write.
        Err(error) if error.is_cancelled() => Response::new(axum::body::Body::empty()),
        Err(error) => {
            let message = error.to_string();
            server.logger().error(
                "compaction_error",
                &[("session_id", id), ("error", message.clone())],
            );
            error_response(StatusCode::CONFLICT, "compaction_failed", &message)
        }
    }
}
