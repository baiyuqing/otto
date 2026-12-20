//! Tests of the builder's usage and task queries and of the redaction
//! boundary inputs in `builder_inputs.rs`.

use super::*;
use otto_redact::redactor::REDACTION_MARKER;
use otto_subagent::record::{ListQuery, Recorder, TaskContext};
use otto_subagent::{Task, TaskStatus};

fn fixture_builder(root: &Path) -> Builder {
    crate::fixtures::builder(root, &root.join("sessions"))
}

/// Records one provider report of 10 input, 2 output and 4 cached input
/// tokens for `session_id` through the builder's usage collector.
fn record_usage(builder: &Builder, session_id: &str) {
    let runtime = crate::fixtures::initial_runtime(builder);
    let session = SharedSession::memory(Header {
        id: session_id.into(),
        workspace: builder.workspace_path.clone(),
        ..Header::default()
    });
    builder
        .usage_collector(&session, &runtime)
        .expect("collector")
        .record(&Event::ProviderUsage {
            usage: Usage {
                input_tokens: 10,
                output_tokens: 2,
                cached_input_tokens: 4,
                ..Default::default()
            },
            present: true,
            cached_input_tokens_present: true,
        })
        .expect("record");
}

#[test]
fn usage_summary_and_analysis_read_the_usage_store() {
    let dir = tempfile::tempdir().expect("temp dir");
    let mut builder = fixture_builder(dir.path());
    let store = Arc::new(otto_usage::Store::open_in_memory().expect("usage store"));
    builder.shared_mut().usage = Some(store);
    record_usage(&builder, "session-1");

    let summary = builder.usage_summary(Some("session-1")).expect("summary");
    assert_eq!(summary.input_tokens, 10);
    assert_eq!(summary.output_tokens, 2);
    assert_eq!(summary.cached_input_tokens, Some(4));
    let other = builder.usage_summary(Some("session-2")).expect("summary");
    assert_eq!(other.input_tokens, 0);

    let analysis = builder
        .usage_analysis(7, Some("session-1"))
        .expect("analysis");
    assert_eq!(analysis.summary.input_tokens, 10);
    assert_eq!(analysis.summary.output_tokens, 2);
    assert_eq!(analysis.daily.len(), 7, "one point per day of the range");
    assert_eq!(
        analysis
            .daily
            .iter()
            .map(|point| point.input_tokens)
            .sum::<i64>(),
        10
    );
}

#[test]
fn usage_queries_without_a_store_report_no_usage_and_one_empty_point_per_day() {
    let dir = tempfile::tempdir().expect("temp dir");
    let builder = fixture_builder(dir.path());
    assert_eq!(
        builder.usage_summary(None).expect("summary"),
        otto_usage::Summary::default()
    );

    let analysis = builder.usage_analysis(3, None).expect("analysis");
    assert_eq!(analysis.summary, otto_usage::Summary::default());
    assert_eq!(analysis.daily.len(), 3);
    assert!(
        analysis
            .daily
            .iter()
            .all(|point| !point.date.is_empty() && point.usage_events == 0)
    );
    builder
        .usage_analysis(0, None)
        .expect_err("a range of zero days is rejected");
}

/// A task store holding one succeeded task `t1` of parent session `parent-1`.
fn task_store() -> Arc<otto_subagent::record::Store> {
    let store = otto_subagent::record::Store::open_in_memory().expect("tasks store");
    let context = TaskContext {
        parent_session: "parent-1".into(),
        workspace: "<workspace>".into(),
        ..Default::default()
    };
    store.upsert(
        &context,
        &Task {
            id: "t1".into(),
            status: TaskStatus::Succeeded,
            prompt: "inspect the parser".into(),
            result: "parser inspected".into(),
            created_at: chrono::DateTime::from_timestamp(1_700_000_000, 0),
            ..Default::default()
        },
    );
    Arc::new(store)
}

#[test]
fn task_queries_read_the_task_recorder() {
    let dir = tempfile::tempdir().expect("temp dir");
    let mut builder = fixture_builder(dir.path());
    builder.shared_mut().task_recorder = Some(task_store());
    let query = ListQuery {
        parent_session: Some("parent-1".into()),
        ..Default::default()
    };

    let listed = builder.tasks_list(&query).expect("list");
    assert_eq!(
        listed
            .tasks
            .iter()
            .map(|row| (
                row.task_id.as_str(),
                row.status.as_str(),
                row.prompt.as_str()
            ))
            .collect::<Vec<_>>(),
        [("t1", "succeeded", "inspect the parser")]
    );
    let observed = builder.tasks_list_observer(&query).expect("observer list");
    assert_eq!(
        observed
            .tasks
            .iter()
            .map(|row| (row.task_id.as_str(), row.status.as_str()))
            .collect::<Vec<_>>(),
        [("t1", "succeeded")]
    );

    let row = builder
        .tasks_get("parent-1", "t1")
        .expect("get")
        .expect("stored row");
    assert_eq!(row.parent_session, "parent-1");
    assert_eq!(row.task_id, "t1");
    assert_eq!(row.prompt, "inspect the parser");
    assert_eq!(row.result, "parser inspected");
    assert_eq!(builder.tasks_get("parent-1", "t2").expect("get"), None);
    assert_eq!(builder.tasks_get("parent-2", "t1").expect("get"), None);
}

#[test]
fn task_queries_without_a_recorder_report_no_tasks() {
    let dir = tempfile::tempdir().expect("temp dir");
    let builder = fixture_builder(dir.path());
    let query = ListQuery::default();
    let listed = builder.tasks_list(&query).expect("list");
    assert!(listed.tasks.is_empty());
    assert_eq!(listed.next_before, "");
    assert!(
        builder
            .tasks_list_observer(&query)
            .expect("observer")
            .tasks
            .is_empty()
    );
    assert_eq!(builder.tasks_get("parent-1", "t1").expect("get"), None);
}

#[test]
fn sub_agent_model_guidance_reaches_the_boundary_check_only_with_the_agent_tool() {
    let dir = tempfile::tempdir().expect("temp dir");
    let mut builder = fixture_builder(dir.path());
    let mut runtime = crate::fixtures::initial_runtime(&builder);
    // A configured child model equal to the API key: the guidance section
    // that lists it would be rewritten by redaction.
    runtime.subagent_models = vec![runtime.api_key.clone()];
    assert_eq!(runtime.api_key, "sk-alpha-secret");

    assert!(
        !builder.boundary_allows_dynamic(Some(&runtime)),
        "with the agent tool the guidance is fixed prompt text, so the boundary closes"
    );

    builder.shared_mut().config.agents.enabled = Some(false);
    assert!(
        builder.boundary_allows_dynamic(Some(&runtime)),
        "without the agent tool no guidance is added, so the boundary stays open"
    );
    runtime.subagent_models.clear();
    assert!(builder.boundary_allows_dynamic(Some(&runtime)));
}

#[test]
fn review_instruction_snapshot_is_the_redacted_workspace_instructions() {
    let dir = tempfile::tempdir().expect("temp dir");
    let builder = fixture_builder(dir.path());
    let runtime = crate::fixtures::initial_runtime(&builder);
    let redactor = builder.boundary_redactor(Some(&runtime));
    assert!(redactor.allows_dynamic_content());

    assert_eq!(
        builder.review_instruction_snapshot("Never print sk-alpha-secret.", &redactor),
        vec![format!("Never print {REDACTION_MARKER}.")]
    );
    assert_eq!(
        builder.review_instruction_snapshot("Run the unit tests first.", &redactor),
        vec!["Run the unit tests first.".to_string()]
    );
}
