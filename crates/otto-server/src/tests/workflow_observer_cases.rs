//! Read-only workflow observer transport and access boundaries.
use super::*;

#[tokio::test]
async fn workflow_observer_reads_only_the_builder_workspace_and_selected_run() {
    use otto::workflow::{Definition, Step, StepKind, Store, WorkflowStore};
    let harness = Harness::new();
    let id = harness.create().await;
    let session = harness.server.lookup(&id).unwrap();
    let builder = session.ctrl.builder();
    let db = std::path::Path::new(&builder.home).join(".otto/workflows.db");
    let store = Store::open(&db).unwrap();
    let definition = Definition {
        name: "review".into(),
        description: String::new(),
        source: String::new(),
        hash: "fixture".into(),
        agents: Vec::new(),
        steps: vec![Step {
            id: "review".into(),
            kind: StepKind::Agent,
            agent: "reviewer".into(),
            prompt: "private input is not observer output".into(),
            needs: Vec::new(),
        }],
    };
    for (run, workspace) in [
        ("own", builder.workspace_path.as_str()),
        ("foreign", "/other-workspace"),
    ] {
        store
            .create_run(run, &definition, workspace, "", "", "", "private input")
            .unwrap();
    }
    let before = store.get_run("own").unwrap().unwrap();
    let base = format!("/v1/sessions/{id}/workflows");
    let reply = harness
        .send("GET", &format!("{base}/observer?selected=own"), None)
        .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    let snapshot: otto::workflow::observer::Snapshot =
        serde_json::from_value(reply.json()).unwrap();
    assert_eq!(snapshot.runs.len(), 1);
    assert_eq!(snapshot.runs[0].id, "own");
    assert_eq!(snapshot.runs[0].status, "running");
    assert_eq!(snapshot.selected.unwrap().steps[0].agent, "reviewer");
    assert!(!reply.body.contains("private input"));
    let foreign = harness
        .send("GET", &format!("{base}/observer?selected=foreign"), None)
        .await;
    assert_eq!(foreign.status, StatusCode::OK);
    assert!(foreign.json()["selected"].is_null());
    let activity = harness.send("GET", &format!("{base}/activity"), None).await;
    assert_eq!(activity.status, StatusCode::OK);
    assert_eq!(
        activity.json(),
        serde_json::json!({"running": 1, "waiting": 0})
    );
    let after = store.get_run("own").unwrap().unwrap();
    assert_eq!(before.status, after.status);
    assert_eq!(before.steps[0].status, after.steps[0].status);
    assert_eq!(*harness.provider.started.borrow(), 0);
}

#[test]
fn workflow_observer_openapi_documents_routes_and_bounded_dtos() {
    let document = std::str::from_utf8(OPENAPI_YAML).unwrap();
    for fragment in [
        "/v1/sessions/{id}/workflows/observer:",
        "/v1/sessions/{id}/workflows/activity:",
        "name: selected, in: query",
        "WorkflowObserverSnapshot:",
        "WorkflowObserverActivity:",
        "maxItems: 100",
        "maxItems: 256",
    ] {
        assert!(
            document.contains(fragment),
            "missing OpenAPI contract: {fragment}"
        );
    }
}

#[tokio::test]
async fn workflow_observer_uses_configured_home_without_initializing_storage() {
    let harness = Harness::new();
    let id = harness.create().await;
    let session = harness.server.lookup(&id).unwrap();
    let builder = session.ctrl.builder();
    let db = std::path::Path::new(&builder.home).join(".otto/workflows.db");
    assert!(!db.exists());
    for (suffix, expected) in [
        (
            "observer",
            serde_json::json!({"runs": [], "selected": null}),
        ),
        ("activity", serde_json::json!({"running": 0, "waiting": 0})),
    ] {
        let reply = harness
            .send(
                "GET",
                &format!("/v1/sessions/{id}/workflows/{suffix}"),
                None,
            )
            .await;
        assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
        assert_eq!(reply.json(), expected);
        assert!(!db.exists(), "inspection must not initialize a database");
    }
}

#[tokio::test]
async fn workflow_observer_reports_storage_errors_and_missing_sessions() {
    let harness = Harness::new();
    let id = harness.create().await;
    let session = harness.server.lookup(&id).unwrap();
    let db = std::path::Path::new(&session.ctrl.builder().home).join(".otto/workflows.db");
    std::fs::create_dir_all(db.parent().unwrap()).unwrap();
    std::fs::write(&db, b"invalid workflow database").unwrap();
    for suffix in ["observer?selected=foreign", "activity"] {
        let reply = harness
            .send(
                "GET",
                &format!("/v1/sessions/{id}/workflows/{suffix}"),
                None,
            )
            .await;
        assert_eq!(
            reply.status,
            StatusCode::SERVICE_UNAVAILABLE,
            "{}",
            reply.body
        );
        assert_eq!(
            reply.json()["error"]["code"],
            "workflow_observer_unavailable"
        );
        let missing = harness
            .send(
                "GET",
                &format!("/v1/sessions/missing/workflows/{suffix}"),
                None,
            )
            .await;
        assert_eq!(missing.status, StatusCode::NOT_FOUND);
    }
    assert_eq!(std::fs::read(db).unwrap(), b"invalid workflow database");
}

#[tokio::test]
async fn workflow_observer_requires_existing_bearer_authentication() {
    let harness = Harness::with(HarnessOptions {
        token: [
            102u8, 105, 120, 116, 117, 114, 101, 45, 116, 111, 107, 101, 110,
        ]
        .into_iter()
        .map(char::from)
        .collect(),
        ..Default::default()
    });
    for suffix in ["observer", "activity"] {
        let path = format!("/v1/sessions/missing/workflows/{suffix}");
        assert_eq!(
            harness.send("GET", &path, None).await.status,
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            harness
                .send_with(
                    "GET",
                    &path,
                    None,
                    &[("authorization", b"Bearer fixture-token")]
                )
                .await
                .status,
            StatusCode::NOT_FOUND
        );
    }
}
