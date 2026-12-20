//! The diagnostics a build connects: with diagnostics enabled on the logger,
//! the main agent and the approval reviewer write `operation_started`
//! records under the session id, the provider type, the model and a fresh
//! operation id.

use super::*;
use serde_json::Value;

const ASSESSMENT: &str = r#"{"risk":"low","user_authorization":"high","outcome":"allow","reason":"The user asked for this read."}"#;

/// Every `operation_started` record in the diagnostic logs under `home`.
fn started_records(home: &Path) -> Vec<Value> {
    std::fs::read_dir(home.join(".otto/logs"))
        .expect("diagnostic log directory")
        .filter_map(Result::ok)
        .filter(|entry| entry.file_name().to_string_lossy().ends_with(".jsonl"))
        .flat_map(|entry| {
            std::fs::read_to_string(entry.path())
                .expect("diagnostic log")
                .lines()
                .map(|line| serde_json::from_str::<Value>(line).expect("JSON record"))
                .collect::<Vec<_>>()
        })
        .filter(|record| record["event"] == "operation_started")
        .collect()
}

/// A builder whose logger writes diagnostics under its home.
fn diagnosing_builder(root: &Path) -> Builder {
    let mut builder = builder(root);
    builder.shared_mut().logger = crate::fixtures::CapturedLog::default().logger();
    builder
        .logger
        .enable_diagnostics(root, "test")
        .expect("enable diagnostics");
    builder
}

fn assert_started(records: &[Value], kind: &str, session_id: &str) {
    let matching: Vec<&Value> = records
        .iter()
        .filter(|record| record["kind"] == kind)
        .collect();
    assert!(!matching.is_empty(), "no {kind} record in {records:?}");
    for record in matching {
        assert_eq!(record["session_id"], session_id, "{record}");
        assert_eq!(record["provider"], "openai-compatible", "{record}");
        assert_eq!(record["model"], "gpt-alpha", "{record}");
        let id = record["operation_id"].as_str().expect("operation id");
        assert!(is_fresh_operation_id(id), "{record}");
    }
}

#[tokio::test]
async fn a_turn_writes_provider_diagnostics_for_the_session() {
    let dir = tempfile::tempdir().expect("temp dir");
    let builder = diagnosing_builder(dir.path());
    let _guard = crate::fixtures::register_provider(builder.home.clone(), answering("done"));
    let runtime = runtime(&builder);
    let session = session(&builder, "session-diagnostics");
    let runner = builder
        .build_runner(&session, &runtime)
        .await
        .expect("build runner");
    run(&runner, "hello").await.expect("turn");

    assert_started(
        &started_records(dir.path()),
        "provider",
        "session-diagnostics",
    );
    runner.close();
    session.close_resources().await;
}

#[tokio::test]
async fn the_session_reviewer_writes_one_shot_diagnostics_for_the_session() {
    let dir = tempfile::tempdir().expect("temp dir");
    let builder = diagnosing_builder(dir.path());
    let _guard = crate::fixtures::register_provider(builder.home.clone(), answering(ASSESSMENT));
    let runtime = runtime(&builder);
    let session = session(&builder, "session-review-diagnostics");
    let runner = builder
        .build_runner(&session, &runtime)
        .await
        .expect("build runner");
    let reviewer = runner
        .review_provider
        .clone()
        .expect("a session with an id has a reviewer");
    let mut context = otto_approval::reviewer::ReviewContext {
        trusted_user_messages: vec!["Read notes.txt.".into()],
        policy_digest: "fixed-instructions-v1".into(),
        ..Default::default()
    };
    context.refresh_digest();
    reviewer
        .assess(
            &super::review_tests::approval_request(),
            &context,
            &CancellationToken::new(),
        )
        .await
        .expect("assessment");

    let records = started_records(dir.path());
    assert_started(&records, "one_shot", "session-review-diagnostics");
    runner.close();
    session.close_resources().await;
}
