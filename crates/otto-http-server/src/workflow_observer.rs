//! Workspace-scoped, read-only workflow projections for polling observers.
//!
//! The routes read the shared workflow database directly. They never compose a
//! workflow runtime or controller and never take the workflow lock, so they
//! answer while another process owns the workspace's workflow lock.
use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::Response;
use serde::Deserialize;

use super::workflows::admit;
use super::{Server, error_response, json_response};

/// Runs per list response when `limit` is absent, and the largest `limit`.
const MAX_LIST_LIMIT: usize = 100;
/// Longest run or step id looked up; the stored id bound is 256 characters.
const MAX_RUN_ID_CHARS: usize = 256;
/// Events per page when `limit` is absent, and the largest `limit`.
const MAX_EVENT_LIMIT: usize = 200;

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ListQuery {
    workspace: Option<String>,
    limit: Option<usize>,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct GetQuery {
    workspace: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct TranscriptQuery {
    workspace: Option<String>,
    attempt: Option<i64>,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct EventsQuery {
    workspace: Option<String>,
    after: Option<i64>,
    limit: Option<usize>,
}

pub(crate) async fn list(
    State(server): State<Arc<Server>>,
    Query(query): Query<ListQuery>,
) -> Response {
    let limit = query.limit.unwrap_or(MAX_LIST_LIMIT);
    if limit > MAX_LIST_LIMIT {
        return error_response(
            StatusCode::BAD_REQUEST,
            "invalid_limit",
            "limit must be at most 100",
        );
    }
    let (db, workspace) = match target(&server, &query.workspace).await {
        Ok(target) => target,
        Err(response) => return response,
    };
    let result = tokio::task::spawn_blocking(move || {
        otto_runtime::workflow::observer::runs(&db, &workspace, limit)
    })
    .await;
    respond(result)
}

pub(crate) async fn get(
    State(server): State<Arc<Server>>,
    Path(run): Path<String>,
    Query(query): Query<GetQuery>,
) -> Response {
    if run.chars().count() > MAX_RUN_ID_CHARS {
        return run_not_found();
    }
    let (db, workspace) = match target(&server, &query.workspace).await {
        Ok(target) => target,
        Err(response) => return response,
    };
    let result = tokio::task::spawn_blocking(move || {
        otto_runtime::workflow::observer::run(&db, &workspace, &run)
    })
    .await;
    match result {
        Ok(Ok(None)) => run_not_found(),
        Ok(Ok(Some(detail))) => json_response(StatusCode::OK, &detail),
        Ok(Err(_)) | Err(_) => unavailable(),
    }
}

pub(crate) async fn step(
    State(server): State<Arc<Server>>,
    Path((run, step)): Path<(String, String)>,
    Query(query): Query<GetQuery>,
) -> Response {
    if run.chars().count() > MAX_RUN_ID_CHARS || step.chars().count() > MAX_RUN_ID_CHARS {
        return step_not_found();
    }
    let (db, workspace) = match target(&server, &query.workspace).await {
        Ok(target) => target,
        Err(response) => return response,
    };
    let result = tokio::task::spawn_blocking(move || {
        otto_runtime::workflow::observer::step(&db, &workspace, &run, &step)
    })
    .await;
    match result {
        Ok(Ok(None)) => step_not_found(),
        Ok(Ok(Some(detail))) => json_response(StatusCode::OK, &detail),
        Ok(Err(_)) | Err(_) => unavailable(),
    }
}

pub(crate) async fn transcript(
    State(server): State<Arc<Server>>,
    Path((run, step)): Path<(String, String)>,
    Query(query): Query<TranscriptQuery>,
) -> Response {
    let attempt = match query.attempt.map(u32::try_from) {
        None => None,
        Some(Ok(attempt)) if attempt >= 1 => Some(attempt),
        Some(_) => {
            return error_response(
                StatusCode::BAD_REQUEST,
                "invalid_attempt",
                "attempt must be at least 1",
            );
        }
    };
    if run.chars().count() > MAX_RUN_ID_CHARS || step.chars().count() > MAX_RUN_ID_CHARS {
        return step_not_found();
    }
    let (db, workspace) = match target(&server, &query.workspace).await {
        Ok(target) => target,
        Err(response) => return response,
    };
    // `None` means an absent step or an absent attempt; a second read tells
    // them apart so each gets its own error code.
    let result = tokio::task::spawn_blocking(move || {
        match otto_runtime::workflow::observer::transcript(&db, &workspace, &run, &step, attempt)? {
            Some(found) => Ok(Ok(found)),
            None => otto_runtime::workflow::observer::step(&db, &workspace, &run, &step)
                .map(|detail| Err(detail.is_some())),
        }
    })
    .await;
    match result {
        Ok(Ok(Ok(found))) => json_response(StatusCode::OK, &found),
        Ok(Ok(Err(true))) => attempt_not_found(),
        Ok(Ok(Err(false))) => step_not_found(),
        Ok(Err(_)) | Err(_) => unavailable(),
    }
}

pub(crate) async fn events(
    State(server): State<Arc<Server>>,
    Path(run): Path<String>,
    Query(query): Query<EventsQuery>,
) -> Response {
    let after = query.after.unwrap_or(0);
    if after < 0 {
        return error_response(
            StatusCode::BAD_REQUEST,
            "invalid_after",
            "after must not be negative",
        );
    }
    let limit = query.limit.unwrap_or(MAX_EVENT_LIMIT);
    if limit == 0 || limit > MAX_EVENT_LIMIT {
        return error_response(
            StatusCode::BAD_REQUEST,
            "invalid_limit",
            "limit must be between 1 and 200",
        );
    }
    if run.chars().count() > MAX_RUN_ID_CHARS {
        return run_not_found();
    }
    let (db, workspace) = match target(&server, &query.workspace).await {
        Ok(target) => target,
        Err(response) => return response,
    };
    let result = tokio::task::spawn_blocking(move || {
        otto_runtime::workflow::observer::events(&db, &workspace, &run, after, limit)
    })
    .await;
    match result {
        Ok(Ok(None)) => run_not_found(),
        Ok(Ok(Some(page))) => json_response(StatusCode::OK, &page),
        Ok(Err(_)) | Err(_) => unavailable(),
    }
}

/// The workflow database and the workspace string that `workflow_runs.workspace`
/// stores for runs of the requested workspace. An absent `workspace` is the
/// startup workspace; otherwise the path is admitted as `GET /v1/workflows`
/// admits it, and the canonical path of the loaded workspace is used.
#[allow(clippy::result_large_err)]
async fn target(
    server: &Server,
    requested: &Option<String>,
) -> Result<(std::path::PathBuf, String), Response> {
    let workspace = match admit(server, requested).await? {
        Some(path) => path,
        None => server.factory.workspaces().await.startup,
    };
    Ok((server.factory.workflow_database(), workspace))
}

fn respond<T: serde::Serialize>(
    result: Result<Result<T, String>, tokio::task::JoinError>,
) -> Response {
    match result {
        Ok(Ok(value)) => json_response(StatusCode::OK, &value),
        Ok(Err(_)) | Err(_) => unavailable(),
    }
}

fn unavailable() -> Response {
    error_response(
        StatusCode::SERVICE_UNAVAILABLE,
        "workflow_observer_unavailable",
        "Workflow observer unavailable; check workflow storage and retry.",
    )
}

fn run_not_found() -> Response {
    error_response(
        StatusCode::NOT_FOUND,
        "workflow_run_not_found",
        "Workflow run not found in this workspace.",
    )
}

fn step_not_found() -> Response {
    error_response(
        StatusCode::NOT_FOUND,
        "workflow_step_not_found",
        "Workflow step not found in this workspace.",
    )
}

fn attempt_not_found() -> Response {
    error_response(
        StatusCode::NOT_FOUND,
        "workflow_attempt_not_found",
        "Workflow attempt not found for this step.",
    )
}
