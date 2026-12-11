//! Read-only workflow observer routes: workspace scope, bounds and auth.
use super::*;
use otto_runtime::workflow::{Definition, Step, StepKind, Store, WorkflowStore};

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
    let other = otto_runtime::fixtures::workspace_dir("observer-other");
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
    let lock = otto_runtime::runtime::workflow::lock_workspace(&harness.factory.builder.home, &own)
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

fn keys(value: &serde_json::Value) -> Vec<String> {
    let mut keys: Vec<_> = value.as_object().unwrap().keys().cloned().collect();
    keys.sort();
    keys
}

/// A run `own` whose only step `review` failed on attempt 1 with "boom".
fn failed_run(harness: &Harness, prompt: &str) -> Store {
    let own = harness.factory.builder.workspace_path.clone();
    let store = Store::open(&database(harness)).unwrap();
    let mut definition = definition();
    definition.steps[0].prompt = prompt.into();
    store
        .create_run("own", &definition, &own, "", "", "m", "input text")
        .unwrap();
    let attempt = store.claim_ready("own", "review", "/transcript").unwrap();
    store
        .finish_attempt("own", "review", attempt, Err("boom"))
        .unwrap();
    store
}

#[tokio::test]
async fn step_returns_prompt_attempts_and_events_with_documented_fields() {
    let harness = Harness::new();
    let store = failed_run(&harness, "the prompt");
    let reply = harness
        .send("GET", &format!("{LIST}/own/steps/review"), None)
        .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    let body = reply.json();
    assert_eq!(
        keys(&body),
        [
            "approval",
            "attempt",
            "attempts",
            "attempts_truncated",
            "events",
            "events_truncated",
            "kind",
            "prompt",
            "prompt_truncated",
            "result",
            "result_truncated",
            "run",
            "source",
            "status",
            "step"
        ]
    );
    assert_eq!(
        (body["run"].as_str(), body["step"].as_str()),
        (Some("own"), Some("review"))
    );
    assert_eq!(body["kind"], "agent");
    assert_eq!(body["status"], "failed");
    assert_eq!(body["attempt"], 1);
    assert_eq!(body["prompt"], "the prompt");
    assert_eq!(body["prompt_truncated"], false);
    assert_eq!(body["result_truncated"], false);
    assert!(body["source"].is_null());
    assert!(body["approval"].is_null());
    assert_eq!(body["attempts_truncated"], false);
    assert_eq!(body["events_truncated"], false);
    let attempts = body["attempts"].as_array().unwrap();
    assert_eq!(attempts.len(), 1);
    assert_eq!(
        keys(&attempts[0]),
        [
            "attempt",
            "elapsed_secs",
            "error",
            "finished_at",
            "started_at",
            "status"
        ]
    );
    assert_eq!(attempts[0]["status"], "failed");
    assert_eq!(attempts[0]["error"], "boom");
    assert!(attempts[0]["elapsed_secs"].is_u64());
    assert!(attempts[0]["finished_at"].is_string());
    let events = body["events"].as_array().unwrap();
    assert!(!events.is_empty(), "{}", reply.body);
    assert_eq!(
        keys(&events[0]),
        ["kind", "occurred_at", "seq", "status", "step_id"]
    );
    assert!(events.iter().all(|event| event["step_id"] == "review"));
    let stored = store.events("own", 0).unwrap();
    assert!(events.len() <= stored.len());
    assert_eq!(*harness.provider.started.borrow(), 0);
}

#[tokio::test]
async fn step_excerpts_are_cut_at_2048_characters() {
    let harness = Harness::new();
    failed_run(&harness, &"p".repeat(2049));
    let reply = harness
        .send("GET", &format!("{LIST}/own/steps/review"), None)
        .await;
    let body = reply.json();
    assert_eq!(body["prompt"].as_str().unwrap().len(), 2048);
    assert_eq!(body["prompt_truncated"], true);
}

#[tokio::test]
async fn step_not_found_for_unknown_foreign_and_oversized_ids() {
    let (harness, other) = harness_with_other();
    let own = harness.factory.builder.workspace_path.clone();
    add_runs(&harness, &[("own", &own), ("theirs", &other)]);
    let long = "x".repeat(257);
    for path in [
        format!("{LIST}/own/steps/missing"),
        format!("{LIST}/unknown/steps/review"),
        format!("{LIST}/theirs/steps/review"),
        format!("{LIST}/{long}/steps/review"),
        format!("{LIST}/own/steps/{long}"),
    ] {
        let reply = harness.send("GET", &path, None).await;
        assert_eq!(
            reply.status,
            StatusCode::NOT_FOUND,
            "{path}: {}",
            reply.body
        );
        assert_eq!(reply.json()["error"]["code"], "workflow_step_not_found");
    }
    let scoped = harness
        .send(
            "GET",
            &format!("{LIST}/theirs/steps/review?workspace={other}"),
            None,
        )
        .await;
    assert_eq!(scoped.status, StatusCode::OK, "{}", scoped.body);
    let forbidden = harness
        .send(
            "GET",
            &format!("{LIST}/theirs/steps/review?workspace=/not-admitted"),
            None,
        )
        .await;
    assert_eq!(forbidden.status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn events_page_with_after_and_next_after_across_two_calls() {
    let harness = Harness::new();
    let store = failed_run(&harness, "p");
    let all = store.events("own", 0).unwrap();
    assert!(all.len() >= 2, "{all:?}");
    let first = harness
        .send("GET", &format!("{LIST}/own/events?limit=1"), None)
        .await;
    assert_eq!(first.status, StatusCode::OK, "{}", first.body);
    let body = first.json();
    assert_eq!(keys(&body), ["events", "more", "next_after"]);
    assert_eq!(body["events"].as_array().unwrap().len(), 1);
    assert_eq!(body["events"][0]["seq"], all[0].seq);
    assert_eq!(body["next_after"], all[0].seq);
    assert_eq!(body["more"], true);
    let second = harness
        .send(
            "GET",
            &format!("{LIST}/own/events?after={}&limit=200", all[0].seq),
            None,
        )
        .await
        .json();
    let seqs: Vec<_> = second["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|event| event["seq"].as_i64().unwrap())
        .collect();
    assert_eq!(
        seqs,
        all[1..].iter().map(|event| event.seq).collect::<Vec<_>>()
    );
    assert_eq!(second["more"], false);
    assert_eq!(second["next_after"], all.last().unwrap().seq);
    let last = all.last().unwrap().seq;
    let empty = harness
        .send("GET", &format!("{LIST}/own/events?after={last}"), None)
        .await
        .json();
    assert_eq!(
        empty,
        serde_json::json!({"events": [], "next_after": last, "more": false})
    );
}

#[tokio::test]
async fn events_validate_parameters_and_hide_unknown_and_foreign_runs() {
    let (harness, other) = harness_with_other();
    let own = harness.factory.builder.workspace_path.clone();
    add_runs(&harness, &[("own", &own), ("theirs", &other)]);
    for (query, code) in [
        ("after=-1", "invalid_after"),
        ("limit=0", "invalid_limit"),
        ("limit=201", "invalid_limit"),
    ] {
        let reply = harness
            .send("GET", &format!("{LIST}/own/events?{query}"), None)
            .await;
        assert_eq!(
            reply.status,
            StatusCode::BAD_REQUEST,
            "{query}: {}",
            reply.body
        );
        assert_eq!(reply.json()["error"]["code"], code);
    }
    for query in ["after=abc", "limit=abc", "limit=-1", "unknown=1"] {
        let reply = harness
            .send("GET", &format!("{LIST}/own/events?{query}"), None)
            .await;
        assert_eq!(
            reply.status,
            StatusCode::BAD_REQUEST,
            "{query}: {}",
            reply.body
        );
    }
    let reply = harness
        .send("GET", &format!("{LIST}/own/events?limit=200"), None)
        .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    let long = "x".repeat(257);
    for path in [
        format!("{LIST}/unknown/events"),
        format!("{LIST}/theirs/events"),
        format!("{LIST}/{long}/events"),
    ] {
        let reply = harness.send("GET", &path, None).await;
        assert_eq!(
            reply.status,
            StatusCode::NOT_FOUND,
            "{path}: {}",
            reply.body
        );
        assert_eq!(reply.json()["error"]["code"], "workflow_run_not_found");
    }
}

#[tokio::test]
async fn step_and_event_routes_follow_the_storage_and_lock_rules() {
    let harness = Harness::new();
    let db = database(&harness);
    let step = format!("{LIST}/own/steps/review");
    let events = format!("{LIST}/own/events");
    let reply = harness.send("GET", &step, None).await;
    assert_eq!(reply.status, StatusCode::NOT_FOUND);
    assert_eq!(
        harness.send("GET", &events, None).await.status,
        StatusCode::NOT_FOUND
    );
    assert!(!db.exists(), "inspection must not initialize a database");

    let store = failed_run(&harness, "p");
    let lock = otto_runtime::runtime::workflow::lock_workspace(
        &harness.factory.builder.home,
        &harness.factory.builder.workspace_path,
    )
    .expect("workflow lock");
    for path in [&step, &events] {
        let reply = harness.send("GET", path, None).await;
        assert_eq!(reply.status, StatusCode::OK, "{path}: {}", reply.body);
    }
    drop(lock);
    drop(store);

    std::fs::write(&db, b"invalid workflow database").unwrap();
    for path in [&step, &events] {
        let reply = harness.send("GET", path, None).await;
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
    }
}

#[tokio::test]
async fn step_and_event_routes_require_bearer_authentication() {
    let harness = Harness::with(HarnessOptions {
        token: "fixture-token".into(),
        ..Default::default()
    });
    for path in [
        format!("{LIST}/missing/steps/review"),
        format!("{LIST}/missing/events"),
    ] {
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
        assert_eq!(authorized.status, StatusCode::NOT_FOUND);
    }
}

#[tokio::test]
async fn transcript_route_returns_documented_keys_and_distinguishes_404_codes() {
    let (harness, other) = harness_with_other();
    let store = failed_run(&harness, "the prompt");
    store
        .create_run("theirs", &definition(), &other, "", "", "m", "input text")
        .unwrap();
    // The recorded path is not under the sessions root, so the state is `missing`.
    let path = format!("{LIST}/own/steps/review/transcript");
    let reply = harness.send("GET", &path, None).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    let json = reply.json();
    assert_eq!(
        keys(&json),
        ["attempt", "entries", "run", "state", "step", "truncated"]
    );
    assert_eq!(
        (json["state"].as_str(), json["attempt"].as_u64()),
        (Some("missing"), Some(1))
    );
    assert!(!reply.body.contains("/transcript\""), "{}", reply.body);
    let explicit = harness
        .send("GET", &format!("{path}?attempt=1"), None)
        .await;
    assert_eq!(explicit.status, StatusCode::OK, "{}", explicit.body);

    for bad in ["attempt=0", "attempt=-1", "attempt=4294967296"] {
        let reply = harness.send("GET", &format!("{path}?{bad}"), None).await;
        assert_eq!(
            reply.status,
            StatusCode::BAD_REQUEST,
            "{bad}: {}",
            reply.body
        );
        assert_eq!(reply.json()["error"]["code"], "invalid_attempt");
    }
    let long = "x".repeat(257);
    for (target, code) in [
        (format!("{path}?attempt=2"), "workflow_attempt_not_found"),
        (
            format!("{LIST}/own/steps/none/transcript"),
            "workflow_step_not_found",
        ),
        (
            format!("{LIST}/unknown/steps/review/transcript"),
            "workflow_step_not_found",
        ),
        (
            format!("{LIST}/theirs/steps/review/transcript"),
            "workflow_step_not_found",
        ),
        (
            format!("{LIST}/{long}/steps/review/transcript"),
            "workflow_step_not_found",
        ),
    ] {
        let reply = harness.send("GET", &target, None).await;
        assert_eq!(
            reply.status,
            StatusCode::NOT_FOUND,
            "{target}: {}",
            reply.body
        );
        assert_eq!(reply.json()["error"]["code"], code, "{target}");
    }

    let lock = otto_runtime::runtime::workflow::lock_workspace(
        &harness.factory.builder.home,
        &harness.factory.builder.workspace_path,
    )
    .expect("workflow lock");
    let locked = harness.send("GET", &path, None).await;
    assert_eq!(locked.status, StatusCode::OK, "{}", locked.body);
    drop(lock);
    drop(store);
    std::fs::write(database(&harness), b"invalid workflow database").unwrap();
    let broken = harness.send("GET", &path, None).await;
    assert_eq!(
        broken.status,
        StatusCode::SERVICE_UNAVAILABLE,
        "{}",
        broken.body
    );
    assert_eq!(
        broken.json()["error"]["code"],
        "workflow_observer_unavailable"
    );
}
