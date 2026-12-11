//! Retiring a session from this server: explicit, irreversible deletion and
//! archiving. Both close an idle session first, then change its files only
//! through the native API. The plain `DELETE /v1/sessions/{id}` remains a close.
use super::*;
use otto_core::session::{PiError, PiErrorKind};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DeleteBody {
    confirm: String,
}

/// What happens to the closed session's files.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Retirement {
    /// Remove history, sub-agent transcripts, sidecars and lease/queue state.
    Delete,
    /// Move the session file to the workspace archive, as TUI `/archive` does.
    Archive,
}

pub(super) async fn delete_handle(
    State(server): State<Arc<Server>>,
    Path(id): Path<String>,
    body: Bytes,
) -> Response {
    let parsed: DeleteBody = match serde_json::from_slice(&body) {
        Ok(parsed) => parsed,
        Err(_) => return bad_request("JSON body must contain a string confirm field"),
    };
    if parsed.confirm != id {
        return bad_request("confirm must exactly match the session id");
    }
    spawn_retirement(server, id, Retirement::Delete).await
}

pub(super) async fn archive_handle(
    State(server): State<Arc<Server>>,
    Path(id): Path<String>,
) -> Response {
    spawn_retirement(server, id, Retirement::Archive).await
}

async fn spawn_retirement(server: Arc<Server>, id: String, retirement: Retirement) -> Response {
    // Keep admission and cleanup alive even if the HTTP request is dropped.
    let task_server = Arc::clone(&server);
    match tokio::spawn(async move { retire(&task_server, &id, retirement).await }).await {
        Ok(response) => response,
        Err(error) => internal_error(&server.log, &error.to_string()),
    }
}

fn retirement_error(server: &Server, error: &PiError) -> Response {
    match error.kind() {
        PiErrorKind::NotFound => not_found(SESSION_NOT_FOUND),
        PiErrorKind::Busy => {
            error_response(StatusCode::CONFLICT, "session_busy", &error.to_string())
        }
        _ => internal_error(&server.log, &error.to_string()),
    }
}

async fn retire(server: &Arc<Server>, id: &str, retirement: Retirement) -> Response {
    let _gate = server.open_gate.lock().await;
    if server.permanently_unavailable(id) {
        return not_found("session not found");
    }
    let (session, registered) = match server.lookup(id) {
        Some(session) => (session, true),
        None => match server.factory.open_classified(id, None).await {
            Ok(ctrl) => (OpenSession::new(ctrl, server.event_settings.clone()), false),
            Err(error) => return retirement_error(server, &error),
        },
    };
    let info = session.ctrl.info();
    if info.session_id != id || info.session_path.is_empty() {
        return internal_error(&server.log, "session has no persistent identity");
    }
    // A native admission closes the gap left by an Arc<Controller> previously
    // handed to an attached frontend. Registry state alone cannot guard it.
    let admission = match session.ctrl.admit_session_operation() {
        Ok(admission) => admission,
        Err(error) => return retirement_error(server, &error),
    };
    // A turn that just ended can still be writing its last events; wait for
    // that, but not for a session that is working.
    let working = session.lock().busy();
    if !working {
        session.events.settled(EVENT_LOG_SETTLE_TIMEOUT).await;
    }
    {
        let mut state = session.lock();
        if !server.idle_session(&session, &state)
            || session.ctrl.resumes_interrupted_turn()
            || session.ctrl.turn_queue().is_some_and(|queue| {
                queue
                    .pending()
                    .iter()
                    .any(|prompt| !session.ctrl.has_input(&prompt.input_id))
            })
            || session
                .ctrl
                .notification_mailbox()
                .is_some_and(|mailbox| !mailbox.is_empty())
        {
            return error_response(
                StatusCode::CONFLICT,
                "session_busy",
                "session has active work",
            );
        }
        if registered
            && !server
                .sessions
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .get(id)
                .is_some_and(|current| Arc::ptr_eq(current, &session))
        {
            return error_response(
                StatusCode::CONFLICT,
                "session_busy",
                "session is being closed",
            );
        }
        state.begin_close();
        // Neither a resume nor an idempotent create retry may bring this id
        // back in this process while its files change, or after they did.
        server
            .permanent_deletions
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(id.to_owned());
        // No actual work is in flight: only our admission is held. Seal native
        // admission before releasing it, rather than cancelling a busy turn.
        session.ctrl.request_close();
        session.closed.cancel();
    }
    if registered && server.remove_if_same(id, &session) {
        server.metrics.sessions_open(-1);
    }
    server.forget_evicted(id);
    session.ctrl.close_resources().await;
    drop(admission);
    let ctrl = Arc::clone(&session.ctrl);
    let closed = tokio::task::spawn_blocking(move || ctrl.close()).await;
    let response = match closed {
        Ok(Ok(())) => change_files(server, &info, retirement).await,
        Ok(Err(error)) => internal_error(&server.log, &error),
        Err(error) => internal_error(&server.log, &error.to_string()),
    };
    // An archive is one file move, the last and only committed change, so a
    // failed archive leaves the session intact and it may be resumed again.
    // A failed delete may be partial, so its id stays unavailable.
    if retirement == Retirement::Archive && !response.status().is_success() {
        server
            .permanent_deletions
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(id);
    }
    response
}

/// The target's writer and lease are released. Never synthesize a filesystem
/// path from an HTTP id, and never change files outside the native API.
async fn change_files(server: &Arc<Server>, info: &app::Info, retirement: Retirement) -> Response {
    let operator = match server.factory.create(Some(&info.workspace)).await {
        Ok(ctrl) => Arc::new(ctrl),
        Err(error) => return internal_error(&server.log, &error),
    };
    let result = match retirement {
        Retirement::Delete => operator
            .delete_session_classified(&info.session_path)
            .await
            .map(|()| None),
        Retirement::Archive => operator
            .archive_session_classified(&info.session_path)
            .await
            .map(|archived| Some(archived.path)),
    };
    let close_result = operator.close_session().await;
    let archived_path = match result {
        Ok(archived_path) => archived_path,
        Err(error) => return retirement_error(server, &error),
    };
    match close_result {
        Ok(()) => match archived_path {
            Some(path) => json_response(
                StatusCode::OK,
                &serde_json::json!({ "archived_path": path }),
            ),
            None => Response::builder()
                .status(StatusCode::NO_CONTENT)
                .body(Body::empty())
                .expect("static response"),
        },
        Err(error) => internal_error(&server.log, &error),
    }
}
