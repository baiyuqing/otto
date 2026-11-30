//! Read-only workflow observer routes: workspace scope, bounds and auth.
use super::*;
use otto::workflow::{Definition, Step, StepKind, Store, WorkflowStore};

const LIST: &str = "/v1/observer/workflows";

fn definition() -> Definition {
    Definition {
        name: "review".into(),
        description: String::new(),
        source: String::new(),
        hash: "fixture".into(),
        agents: Vec::new(),
        steps: vec![Step {
            id: "review".into(),
            kind: StepKind::Agent,
            agent: "reviewer".into(),
            prompt: "private prompt is not observer output".into(),
            needs: Vec::new(),
        }],
    }
}

fn database(harness: &Harness) -> std::path::PathBuf {
    std::path::Path::new(&harness.factory.builder.home).join(".otto/workflows.db")
}

fn add_runs(harness: &Harness, runs: &[(&str, &str)]) -> Store {
    let store = Store::open(&database(harness)).unwrap();
    for (run, workspace) in runs {
        store
            .create_run(run, &definition(), workspace, "", "", "m", "input text")
            .unwrap();
    }
    store
}

fn harness_with_other() -> (Harness, String) {
    let other = otto::fixtures::workspace_dir("observer-other");
    let harness = Harness::with(HarnessOptions {
        workspaces: FakeWorkspaces {
            admitted: vec![other.clone()],
            ..FakeWorkspaces::default()
        },
        ..HarnessOptions::default()
    });
    (harness, other)
}

#[tokio::test]
async fn list_reads_startup_and_admitted_workspaces_with_documented_fields() {
    let (harness, other) = harness_with_other();
    let own = harness.factory.builder.workspace_path.clone();
    let store = add_runs(
        &harness,
        &[
            ("own", &own),
            ("theirs", &other),
            ("foreign", "/not-admitted"),
        ],
    );
    let before = store.get_run("own").unwrap().unwrap();

    let reply = harness.send("GET", LIST, None).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    let body = reply.json();
    assert_eq!(body["running"], 1);
    assert_eq!(body["waiting"], 0);
    assert_eq!(body["truncated"], false);
    let runs = body["runs"].as_array().unwrap();
    assert_eq!(runs.len(), 1);
    let mut keys: Vec<_> = runs[0].as_object().unwrap().keys().cloned().collect();
    keys.sort();
    assert_eq!(
        keys,
        ["created_at", "elapsed_secs", "id", "status", "workflow"]
    );
    assert_eq!(runs[0]["id"], "own");
    assert_eq!(runs[0]["workflow"], "review");
    assert_eq!(runs[0]["status"], "running");
    assert!(runs[0]["created_at"].is_string());
    assert!(runs[0]["elapsed_secs"].is_u64());
    assert!(!reply.body.contains("private prompt"));

    let reply = harness
        .send("GET", &format!("{LIST}?workspace={other}"), None)
        .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert_eq!(reply.json()["runs"][0]["id"], "theirs");
    assert_eq!(reply.json()["runs"].as_array().unwrap().len(), 1);

    let after = store.get_run("own").unwrap().unwrap();
    assert_eq!(before.status, after.status);
    assert_eq!(before.steps[0].status, after.steps[0].status);
    assert_eq!(*harness.provider.started.borrow(), 0);
}

#[tokio::test]
async fn unadmitted_workspace_is_forbidden_on_both_routes() {
    let (harness, _other) = harness_with_other();
    let own = harness.factory.builder.workspace_path.clone();
    add_runs(&harness, &[("own", &own), ("foreign", "/not-admitted")]);
    for path in [
        format!("{LIST}?workspace=/not-admitted"),
        format!("{LIST}/foreign?workspace=/not-admitted"),
    ] {
        let reply = harness.send("GET", &path, None).await;
        assert_eq!(
            reply.status,
            StatusCode::FORBIDDEN,
            "{path}: {}",
            reply.body
        );
        assert!(!reply.body.contains("foreign"), "{}", reply.body);
    }
}

#[tokio::test]
async fn limit_is_validated_and_zero_returns_counts_only() {
    let harness = Harness::new();
    let own = harness.factory.builder.workspace_path.clone();
    add_runs(&harness, &[("one", &own), ("two", &own), ("three", &own)]);

    for limit in ["101", "1000000"] {
        let reply = harness
            .send("GET", &format!("{LIST}?limit={limit}"), None)
            .await;
        assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{}", reply.body);
        assert_eq!(reply.json()["error"]["code"], "invalid_limit");
    }
    let reply = harness
        .send("GET", &format!("{LIST}?limit=abc"), None)
        .await;
    assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{}", reply.body);

    let reply = harness.send("GET", &format!("{LIST}?limit=0"), None).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert_eq!(
        reply.json(),
        serde_json::json!({"runs": [], "running": 3, "waiting": 0, "truncated": true})
    );

    let reply = harness.send("GET", &format!("{LIST}?limit=2"), None).await;
    assert_eq!(reply.json()["runs"].as_array().unwrap().len(), 2);
    assert_eq!(reply.json()["truncated"], true);
    assert_eq!(reply.json()["running"], 3);
    let reply = harness
        .send("GET", &format!("{LIST}?limit=100"), None)
        .await;
    assert_eq!(reply.json()["runs"].as_array().unwrap().len(), 3);
    assert_eq!(reply.json()["truncated"], false);
}

#[tokio::test]
async fn get_returns_run_detail_and_hides_unknown_foreign_and_oversized_ids() {
    let (harness, other) = harness_with_other();
    let own = harness.factory.builder.workspace_path.clone();
    add_runs(&harness, &[("own", &own), ("theirs", &other)]);

    let reply = harness.send("GET", &format!("{LIST}/own"), None).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    let body = reply.json();
    assert_eq!(body["summary"]["id"], "own");
    assert_eq!(body["summary"]["status"], "running");
    assert_eq!(body["model"], "m");
    assert!(body["forked_from_run_id"].is_null());
    assert_eq!(body["input"], "input text");
    assert_eq!(body["input_truncated"], false);
    let step = &body["steps"][0];
    assert_eq!(step["id"], "review");
    assert_eq!(step["kind"], "agent");
    assert_eq!(step["agent"], "reviewer");
    assert_eq!(step["needs"], serde_json::json!([]));
    assert_eq!(step["attempt"], 0);
    assert_eq!(step["error"], "");
    assert!(step["started_at"].is_null());
    assert!(step["finished_at"].is_null());
    assert!(step["elapsed_secs"].is_null());
    assert_eq!(step["reused"], false);
    assert!(!reply.body.contains("private prompt"));

    // The same id under another admitted workspace is found only there.
    let foreign = harness.send("GET", &format!("{LIST}/theirs"), None).await;
    assert_eq!(foreign.status, StatusCode::NOT_FOUND, "{}", foreign.body);
    assert_eq!(foreign.json()["error"]["code"], "workflow_run_not_found");
    let scoped = harness
        .send("GET", &format!("{LIST}/theirs?workspace={other}"), None)
        .await;
    assert_eq!(scoped.status, StatusCode::OK, "{}", scoped.body);
    let missing = harness.send("GET", &format!("{LIST}/unknown"), None).await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
    assert_eq!(missing.json()["error"]["code"], "workflow_run_not_found");

    // An id over 256 characters is refused before storage is read: with an
    // unreadable database it is still 404, not 503.
    let long = "x".repeat(257);
    std::fs::write(database(&harness), b"invalid workflow database").unwrap();
    let reply = harness.send("GET", &format!("{LIST}/{long}"), None).await;
    assert_eq!(reply.status, StatusCode::NOT_FOUND, "{}", reply.body);
    assert_eq!(reply.json()["error"]["code"], "workflow_run_not_found");
}

#[tokio::test]
async fn absent_database_is_an_empty_list_and_is_not_created() {
    let harness = Harness::new();
    let db = database(&harness);
    assert!(!db.exists());
    let reply = harness.send("GET", LIST, None).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert_eq!(
        reply.json(),
        serde_json::json!({"runs": [], "running": 0, "waiting": 0, "truncated": false})
    );
    let reply = harness.send("GET", &format!("{LIST}/any"), None).await;
    assert_eq!(reply.status, StatusCode::NOT_FOUND);
    assert_eq!(reply.json()["error"]["code"], "workflow_run_not_found");
    assert!(!db.exists(), "inspection must not initialize a database");
}

#[tokio::test]
async fn unreadable_database_is_unavailable_and_left_unchanged() {
    let harness = Harness::new();
    let db = database(&harness);
    std::fs::create_dir_all(db.parent().unwrap()).unwrap();
    std::fs::write(&db, b"invalid workflow database").unwrap();
    for path in [
        LIST.to_string(),
        format!("{LIST}/run"),
        format!("{LIST}?limit=0"),
    ] {
        let reply = harness.send("GET", &path, None).await;
        assert_eq!(
            reply.status,
            StatusCode::SERVICE_UNAVAILABLE,
            "{path}: {}",
            reply.body
        );
        assert_eq!(
            reply.json()["error"]["code"],
            "workflow_observer_unavailable"
        );
    }
    assert_eq!(std::fs::read(db).unwrap(), b"invalid workflow database");
}

#[tokio::test]
async fn reads_succeed_while_another_holder_owns_the_workflow_lock() {
    let harness = Harness::new();
    let own = harness.factory.builder.workspace_path.clone();
    add_runs(&harness, &[("own", &own)]);
    let lock = otto::runtime::workflow::lock_workspace(&harness.factory.builder.home, &own)
        .expect("workflow lock");
    let list = harness.send("GET", LIST, None).await;
    assert_eq!(list.status, StatusCode::OK, "{}", list.body);
    assert_eq!(list.json()["runs"][0]["id"], "own");
    let detail = harness.send("GET", &format!("{LIST}/own"), None).await;
    assert_eq!(detail.status, StatusCode::OK, "{}", detail.body);
    drop(lock);
}

#[test]
fn removed_session_routes_are_gone_and_openapi_documents_the_new_ones() {
    use crate::authorization::OperationId;
    let paths: Vec<_> = OperationId::ALL.iter().map(|id| id.path()).collect();
    assert!(
        !paths
            .iter()
            .any(|path| path.contains("/workflows/observer"))
    );
    assert!(
        !paths
            .iter()
            .any(|path| path.contains("/workflows/activity"))
    );
    let document = std::str::from_utf8(OPENAPI_YAML).unwrap();
    for fragment in [
        "/v1/observer/workflows:",
        "/v1/observer/workflows/{run}:",
        "WorkflowObserverRunList:",
        "WorkflowObserverRunDetail:",
        "WorkflowObserverNode:",
        "maxItems: 100",
        "maxItems: 256",
    ] {
        assert!(
            document.contains(fragment),
            "missing OpenAPI contract: {fragment}"
        );
    }
    assert!(!document.contains("WorkflowObserverSnapshot"));
    assert!(!document.contains("/workflows/activity"));
}

#[tokio::test]
async fn observer_routes_require_existing_bearer_authentication() {
    let harness = Harness::with(HarnessOptions {
        token: "fixture-token".into(),
        ..Default::default()
    });
    for path in [LIST.to_string(), format!("{LIST}/missing")] {
        assert_eq!(
            harness.send("GET", &path, None).await.status,
            StatusCode::UNAUTHORIZED
        );
        let authorized = harness
            .send_with(
                "GET",
                &path,
                None,
                &[("authorization", b"Bearer fixture-token")],
            )
            .await;
        assert_ne!(authorized.status, StatusCode::UNAUTHORIZED);
    }
}
