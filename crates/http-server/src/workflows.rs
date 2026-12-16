//! The workflow routes: `/v1/workflows*`.
//!
//! They read and change `~/.otto/workflow-runs.db` through
//! [`otto_workflow::driver::Service`]. Every route is limited to workspaces
//! this server has loaded. A submit honours the `Idempotency-Key` header;
//! decisions and stops are conditional transitions that take an optional
//! `expected_revision` and answer 409 on a conflict.

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use serde::{Deserialize, Serialize};

use super::{Server, bad_request, error_response, json_response, not_found};
use otto_workflow::driver::{Service, Submit, SystemClock};
use otto_workflow::store::{Error, Run, Submitted};

// SECTION: helpers

/// The longest accepted `Idempotency-Key` header.
const MAX_KEY_BYTES: usize = 256;

#[derive(Debug, Deserialize)]
pub struct WorkspaceQuery {
    workspace: Option<String>,
    limit: Option<usize>,
}

#[derive(Debug, Serialize)]
struct RunList {
    runs: Vec<Run>,
}

#[derive(Debug, Serialize)]
struct SubmitResponse {
    created: bool,
    run: Run,
}

/// The service of a loaded workspace: `workspace` when given, else the
/// startup workspace. A path the server has not loaded is refused.
// A ready `Response` is the error: handlers return it unchanged.
#[allow(clippy::result_large_err)]
async fn service_for(server: &Server, workspace: Option<&str>) -> Result<Service, Response> {
    let Some(store) = server.workflow.clone() else {
        return Err(error_response(
            StatusCode::SERVICE_UNAVAILABLE,
            "workflow_store_unavailable",
            "~/.otto/workflow-runs.db could not be opened",
        ));
    };
    let list = server.factory.workspaces().await;
    let path = workspace.unwrap_or(&list.startup).to_string();
    if !list.loaded.iter().any(|loaded| loaded.path == path) {
        return Err(not_found("workspace not loaded"));
    }
    Ok(Service {
        store,
        clock: Arc::new(SystemClock),
        workspace: path,
        owner: format!("serve-{}", std::process::id()),
    })
}

fn store_error(error: Error) -> Response {
    match error {
        Error::NotFound => not_found("workflow run not found"),
        Error::Conflict(why) => error_response(StatusCode::CONFLICT, "conflict", &why),
        Error::Owned => error_response(StatusCode::CONFLICT, "owned", &error.to_string()),
        Error::Storage(why) => error_response(StatusCode::INTERNAL_SERVER_ERROR, "storage", &why),
    }
}

// A ready `Response` is the error: handlers return it unchanged.
#[allow(clippy::result_large_err)]
fn idempotency_key(headers: &HeaderMap) -> Result<String, Response> {
    let Some(value) = headers.get("idempotency-key") else {
        return Ok(String::new());
    };
    let key = value
        .to_str()
        .map_err(|_| bad_request("Idempotency-Key must be visible ASCII"))?;
    if key.is_empty() || key.len() > MAX_KEY_BYTES {
        return Err(bad_request("Idempotency-Key must be 1 to 256 bytes"));
    }
    Ok(key.to_string())
}

// SECTION: handlers

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SubmitRequest {
    #[serde(default)]
    workspace: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    yaml: Option<String>,
    #[serde(default)]
    parameters: BTreeMap<String, String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecideRequest {
    step: String,
    decision: String,
    #[serde(default)]
    expected_revision: Option<i64>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StopRequest {
    #[serde(default)]
    expected_revision: Option<i64>,
}

/// `GET /v1/workflows`: the newest runs of a loaded workspace.
pub async fn list(
    State(server): State<Arc<Server>>,
    Query(query): Query<WorkspaceQuery>,
) -> Response {
    let service = match service_for(&server, query.workspace.as_deref()).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service.list(query.limit.unwrap_or(50).clamp(1, 500)) {
        Ok(runs) => json_response(StatusCode::OK, &RunList { runs }),
        Err(error) => store_error(error),
    }
}

/// `POST /v1/workflows`: validates and stores a run. With an
/// `Idempotency-Key`, a repeat of the same request answers 200 with the
/// original run; the same key with a different request answers 409.
pub async fn submit(
    State(server): State<Arc<Server>>,
    headers: HeaderMap,
    Json(request): Json<SubmitRequest>,
) -> Response {
    let key = match idempotency_key(&headers) {
        Ok(key) => key,
        Err(response) => return response,
    };
    let service = match service_for(&server, request.workspace.as_deref()).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    let bundle = match (&request.name, &request.yaml) {
        (Some(name), None) => otto_workflow::catalog::load_named(&service.workspace, name),
        (None, Some(yaml)) => otto_workflow::catalog::load_text(&service.workspace, yaml),
        _ => return bad_request("give exactly one of name or yaml"),
    };
    let bundle = match bundle {
        Ok(bundle) => bundle,
        Err(message) => return bad_request(&message),
    };
    match service.submit(Submit {
        bundle,
        parameters: request.parameters,
        idempotency_key: key,
    }) {
        Ok(Submitted::Created(run)) => {
            server.workflow_wake.notify_one();
            json_response(StatusCode::CREATED, &SubmitResponse { created: true, run })
        }
        Ok(Submitted::Existing(run)) => json_response(
            StatusCode::OK,
            &SubmitResponse {
                created: false,
                run,
            },
        ),
        Err(Error::Conflict(why)) if why.starts_with("invalid workflow") => bad_request(&why),
        Err(error) => store_error(error),
    }
}

/// `GET /v1/workflows/{run_id}`.
pub async fn get(
    State(server): State<Arc<Server>>,
    Path(run_id): Path<String>,
    Query(query): Query<WorkspaceQuery>,
) -> Response {
    let service = match service_for(&server, query.workspace.as_deref()).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service.get(&run_id) {
        Ok(run) => json_response(StatusCode::OK, &run),
        Err(error) => store_error(error),
    }
}

/// `GET /v1/workflows/{run_id}/events`: the run's append-only audit log.
pub async fn events(
    State(server): State<Arc<Server>>,
    Path(run_id): Path<String>,
    Query(query): Query<EventsQuery>,
) -> Response {
    let service = match service_for(&server, query.workspace.as_deref()).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    if let Err(error) = service.get(&run_id) {
        return store_error(error);
    }
    match service.store.events(&run_id, query.after.unwrap_or(0), 500) {
        Ok(events) => json_response(StatusCode::OK, &serde_json::json!({ "events": events })),
        Err(error) => store_error(error),
    }
}

#[derive(Debug, Deserialize)]
pub struct EventsQuery {
    workspace: Option<String>,
    after: Option<i64>,
}

/// `POST /v1/workflows/{run_id}/decisions`: answers a waiting step.
/// Repeating the applied decision answers 200 with the run unchanged.
pub async fn decide(
    State(server): State<Arc<Server>>,
    Path(run_id): Path<String>,
    Query(query): Query<WorkspaceQuery>,
    Json(request): Json<DecideRequest>,
) -> Response {
    let Some(decision) = otto_workflow::tools::parse_decision(&request.decision) else {
        return bad_request("decision must be approve, reject, retry, skip or fail");
    };
    let service = match service_for(&server, query.workspace.as_deref()).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service.decide(&run_id, &request.step, decision, request.expected_revision) {
        Ok(run) => {
            server.workflow_wake.notify_one();
            json_response(StatusCode::OK, &run)
        }
        Err(error) => store_error(error),
    }
}

/// `POST /v1/workflows/{run_id}/stop`. Stopping a stopped run is a no-op.
/// An empty body is no condition; any other body must be a valid
/// [`StopRequest`], so a malformed `expected_revision` is never ignored.
pub async fn stop(
    State(server): State<Arc<Server>>,
    Path(run_id): Path<String>,
    Query(query): Query<WorkspaceQuery>,
    body: axum::body::Bytes,
) -> Response {
    let request = if body.iter().all(u8::is_ascii_whitespace) {
        StopRequest::default()
    } else {
        match serde_json::from_slice::<StopRequest>(&body) {
            Ok(request) => request,
            Err(error) => return bad_request(&format!("invalid stop request: {error}")),
        }
    };
    let service = match service_for(&server, query.workspace.as_deref()).await {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service.stop(&run_id, request.expected_revision) {
        Ok(run) => {
            server.workflow_wake.notify_one();
            json_response(StatusCode::OK, &run)
        }
        Err(error) => store_error(error),
    }
}

impl Server {
    /// Starts the workflow worker for `otto serve` on a session of the startup
    /// workspace that is registered like any client session and pinned, so the
    /// idle sweep never closes it. Approval requests of its tool steps and its
    /// workflow notices then reach clients through the existing session,
    /// approval and notice routes. `None` when the run store is unavailable or
    /// the session cannot be created.
    pub async fn start_workflow_worker(
        self: &Arc<Self>,
        shutdown: tokio_util::sync::CancellationToken,
    ) -> Option<tokio::task::JoinHandle<()>> {
        self.workflow.as_ref()?;
        let ctrl = self.factory.create(None).await.ok()?;
        let _ = ctrl.rename_session("workflow worker");
        let session = self.register(ctrl);
        let id = session.ctrl.info().session_id;
        self.pin_session(&id);
        otto_controller::workflow::spawn_worker(Arc::clone(&session.ctrl), shutdown)
    }
}
