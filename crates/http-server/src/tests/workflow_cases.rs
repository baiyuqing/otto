//! Route tests for `/v1/workflows*`: submit idempotency, conditional
//! decisions and stops, and refusal of unloaded workspaces.

use std::sync::Arc;

use super::harness::{Harness, HarnessOptions};

const FLOW: &str = "apiVersion: otto.dev/v1alpha1\nkind: Workflow\nmetadata: { name: gated }\nspec:\n  entrypoint: wait\n  templates:\n  - name: wait\n    suspend: {}\n";

fn harness() -> Harness {
    Harness::with(HarnessOptions {
        workflow: Some(Arc::new(
            otto_workflow::sqlite::SqliteStore::open_in_memory().unwrap(),
        )),
        ..HarnessOptions::default()
    })
}

const JSON: (&str, &[u8]) = ("content-type", b"application/json");

async fn post(h: &Harness, path: &str, body: &str, key: Option<&[u8]>) -> super::harness::Reply {
    match key {
        Some(key) => {
            h.send_with("POST", path, Some(body), &[JSON, ("idempotency-key", key)])
                .await
        }
        None => h.send_with("POST", path, Some(body), &[JSON]).await,
    }
}

fn body() -> String {
    serde_json::json!({ "yaml": FLOW }).to_string()
}

#[tokio::test]
async fn submit_with_an_idempotency_key_returns_the_original_run() {
    let h = harness();
    let first = post(&h, "/v1/workflows", &body(), Some(b"k1")).await;
    assert_eq!(first.status, 201);
    let id = first.json()["run"]["id"].as_str().unwrap().to_string();

    let again = post(&h, "/v1/workflows", &body(), Some(b"k1")).await;
    assert_eq!(again.status, 200);
    assert_eq!(again.json()["created"], false);
    assert_eq!(again.json()["run"]["id"], id.as_str());

    let changed = serde_json::json!({ "yaml": FLOW.replace("gated", "other") }).to_string();
    let conflict = post(&h, "/v1/workflows", &changed, Some(b"k1")).await;
    assert_eq!(conflict.status, 409);

    let listed = h.send("GET", "/v1/workflows", None).await;
    assert_eq!(listed.status, 200);
    assert_eq!(listed.json()["runs"].as_array().unwrap().len(), 1);
    assert_eq!(
        h.send("GET", &format!("/v1/workflows/{id}"), None)
            .await
            .status,
        200
    );
    assert_eq!(
        h.send("GET", "/v1/workflows/missing", None).await.status,
        404
    );
    assert_eq!(
        h.send("GET", &format!("/v1/workflows/{id}/events"), None)
            .await
            .status,
        200
    );
}

#[tokio::test]
async fn invalid_definitions_and_unloaded_workspaces_are_refused() {
    let h = harness();
    let bad =
        serde_json::json!({ "yaml": FLOW.replace("suspend: {}", "container: {}") }).to_string();
    assert_eq!(post(&h, "/v1/workflows", &bad, None).await.status, 400);
    let both = serde_json::json!({ "yaml": FLOW, "name": "x" }).to_string();
    assert_eq!(post(&h, "/v1/workflows", &both, None).await.status, 400);
    assert_eq!(
        h.send("GET", "/v1/workflows?workspace=/not/loaded", None)
            .await
            .status,
        404
    );
}

#[tokio::test]
async fn stop_and_decide_are_conditional_and_repeatable() {
    let h = harness();
    let id = post(&h, "/v1/workflows", &body(), None).await.json()["run"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let stale = serde_json::json!({ "expected_revision": 99 }).to_string();
    assert_eq!(
        post(&h, &format!("/v1/workflows/{id}/stop"), &stale, None)
            .await
            .status,
        409
    );
    let stopped = post(&h, &format!("/v1/workflows/{id}/stop"), "{}", None).await;
    assert_eq!(stopped.status, 200);
    let revision = stopped.json()["revision"].clone();
    let repeat = post(&h, &format!("/v1/workflows/{id}/stop"), "{}", None).await;
    assert_eq!(repeat.status, 200);
    assert_eq!(
        repeat.json()["revision"],
        revision,
        "a repeated stop changes nothing"
    );

    let decision = serde_json::json!({ "step": "main", "decision": "approve" }).to_string();
    assert_eq!(
        post(
            &h,
            &format!("/v1/workflows/{id}/decisions"),
            &decision,
            None
        )
        .await
        .status,
        409,
        "a stopping run takes no decision"
    );
    let unknown = serde_json::json!({ "step": "main", "decision": "maybe" }).to_string();
    assert_eq!(
        post(&h, &format!("/v1/workflows/{id}/decisions"), &unknown, None)
            .await
            .status,
        400
    );
}

#[tokio::test]
async fn a_missing_store_answers_503() {
    let h = Harness::new();
    assert_eq!(h.send("GET", "/v1/workflows", None).await.status, 503);
}
