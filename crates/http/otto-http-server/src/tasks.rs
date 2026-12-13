//! The sub-agent task routes.
//!
//! The wire record itself lives in [`otto_application::app::tasks::Task`].
//!
//! [`otto_application::app::tasks::task_view`] answers `None` for a runner that tracks no
//! tasks, in which case `GET .../tasks` returns an empty list and the two
//! per-task routes answer 404.

use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::Response;
use otto_core::model::Message;
use serde::Serialize;

use super::{Server, error_response, json_response, not_found};
use otto_application::app::tasks::{TASK_FINISHED, Task};

#[derive(Debug, Serialize)]
struct TaskListResponse {
    tasks: Vec<Task>,
}

#[derive(Debug, Serialize)]
struct TaskDetail {
    #[serde(flatten)]
    task: Task,
    history: Vec<Message>,
}

pub async fn list(State(server): State<Arc<Server>>, Path(id): Path<String>) -> Response {
    let Some(session) = server.lookup(&id) else {
        return not_found("session not found");
    };
    let tasks = match session.ctrl.tasks() {
        Some(tasks) => tasks.list(),
        None => Vec::new(),
    };
    json_response(StatusCode::OK, &TaskListResponse { tasks })
}

pub async fn observer(State(server): State<Arc<Server>>, Path(id): Path<String>) -> Response {
    let Some(session) = server.lookup(&id) else {
        return not_found("session not found");
    };
    let ctrl = Arc::clone(&session.ctrl);
    match tokio::task::spawn_blocking(move || ctrl.observer_snapshot()).await {
        Ok(Ok(snapshot)) => json_response(StatusCode::OK, &snapshot),
        Ok(Err(_)) | Err(_) => error_response(
            StatusCode::SERVICE_UNAVAILABLE,
            "observer_unavailable",
            "Child observer unavailable; retry or reopen the session.",
        ),
    }
}

pub async fn get(
    State(server): State<Arc<Server>>,
    Path((id, task_id)): Path<(String, String)>,
) -> Response {
    let Some(session) = server.lookup(&id) else {
        return not_found("session not found");
    };
    let Some(tasks) = session.ctrl.tasks() else {
        return not_found("task not found");
    };
    let Some(task) = tasks.get(&task_id) else {
        return not_found("task not found");
    };
    json_response(
        StatusCode::OK,
        &TaskDetail {
            task,
            // An empty Vec serializes as "[]".
            history: tasks.history(&task_id).unwrap_or_default(),
        },
    )
}

pub async fn cancel(
    State(server): State<Arc<Server>>,
    Path((id, task_id)): Path<(String, String)>,
) -> Response {
    let Some(session) = server.lookup(&id) else {
        return not_found("session not found");
    };
    let Some(tasks) = session.ctrl.tasks() else {
        return not_found("task not found");
    };
    match tasks.cancel(&task_id) {
        Ok(()) => match tasks.get(&task_id) {
            Some(task) => json_response(StatusCode::OK, &task),
            None => not_found("task not found"),
        },
        Err(error) if error == TASK_FINISHED => {
            error_response(StatusCode::CONFLICT, "task_done", "task already finished")
        }
        Err(_) => not_found("task not found"),
    }
}
