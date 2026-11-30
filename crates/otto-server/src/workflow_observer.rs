//! Session-authorized, read-only workflow projections. Never composes a runtime.
use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::Response;
use serde::Deserialize;

use super::{Server, error_response, json_response, not_found};

#[derive(Default, Deserialize)]
pub(crate) struct Selection {
    selected: Option<String>,
}

pub(crate) async fn snapshot(
    State(server): State<Arc<Server>>,
    Path(id): Path<String>,
    Query(selection): Query<Selection>,
) -> Response {
    let Some(session) = server.lookup(&id) else {
        return not_found("session not found");
    };
    let builder = Arc::clone(session.ctrl.builder());
    let result = tokio::task::spawn_blocking(move || {
        let db = std::path::Path::new(&builder.home).join(".otto/workflows.db");
        otto::workflow::observer::snapshot(
            &db,
            &builder.workspace_path,
            selection.selected.as_deref(),
        )
    })
    .await;
    respond(result)
}

pub(crate) async fn activity(
    State(server): State<Arc<Server>>,
    Path(id): Path<String>,
) -> Response {
    let Some(session) = server.lookup(&id) else {
        return not_found("session not found");
    };
    let builder = Arc::clone(session.ctrl.builder());
    let result = tokio::task::spawn_blocking(move || {
        let db = std::path::Path::new(&builder.home).join(".otto/workflows.db");
        otto::workflow::observer::activity(&db, &builder.workspace_path)
    })
    .await;
    respond(result)
}

fn respond<T: serde::Serialize>(
    result: Result<Result<T, String>, tokio::task::JoinError>,
) -> Response {
    match result {
        Ok(Ok(value)) => json_response(StatusCode::OK, &value),
        Ok(Err(_)) | Err(_) => error_response(
            StatusCode::SERVICE_UNAVAILABLE,
            "workflow_observer_unavailable",
            "Workflow observer unavailable; check workflow storage and retry.",
        ),
    }
}
