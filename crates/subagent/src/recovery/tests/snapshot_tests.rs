//! The task snapshot activation imports, the recovered-result notification it
//! queues, and the coverage summary it writes as the first diagnostic.

use super::*;
use crate::tasks::ModelSource;
use otto_core::model::FinishReason;

const INTERRUPTED_ERROR: &str = "Recovered after owner loss; no execution is running. Inspect uncertain tool effects before explicit resume.";

fn record(final_status: Option<&str>) -> interrupted::ChildRecord {
    interrupted::ChildRecord {
        path: std::path::PathBuf::from("children/t7-childt7.jsonl"),
        evidence: None,
        task_id: "t7".into(),
        attempt_id: "attempt-7".into(),
        name: "worker".into(),
        agent: "reviewer".into(),
        description: "review the change".into(),
        prompt: "review it".into(),
        model: "test-model".into(),
        model_source: ModelSource::Explicit,
        context: "fork".into(),
        definition: None,
        started: true,
        unanswered: Vec::new(),
        last_assistant_text: "final answer".into(),
        final_status: final_status.map(str::to_owned),
    }
}

fn expected(status: TaskStatus, error: &str) -> Task {
    Task {
        id: "t7".into(),
        attempt_id: "attempt-7".into(),
        name: "worker".into(),
        agent: "reviewer".into(),
        description: "review the change".into(),
        prompt: "review it".into(),
        context: "fork".into(),
        model: "test-model".into(),
        model_source: ModelSource::Explicit,
        status,
        session_path: "children/t7-childt7.jsonl".into(),
        result: "final answer".into(),
        error: error.into(),
        ..Task::default()
    }
}

#[test]
fn snapshot_copies_every_record_field_and_maps_each_terminal_status() {
    let cases = [
        (Some("succeeded"), TaskStatus::Succeeded, ""),
        (Some("failed"), TaskStatus::Failed, ""),
        (Some("canceled"), TaskStatus::Canceled, ""),
        (
            Some("interrupted"),
            TaskStatus::Interrupted,
            INTERRUPTED_ERROR,
        ),
        (None, TaskStatus::Interrupted, INTERRUPTED_ERROR),
    ];
    for (final_status, status, error) in cases {
        assert_eq!(
            snapshot(&record(final_status)),
            expected(status, error),
            "{final_status:?}"
        );
    }
}

/// A child transcript written before `otto.task_attempt` existed: a spec, an
/// assistant answer and a terminal result, with no attempt entry.
fn legacy_child(parent: &Path, id: &str) -> std::path::PathBuf {
    let child_id = format!("child{id}");
    let store = Store::create_child_lazy(
        parent,
        &format!("{id}-{child_id}"),
        Header {
            id: child_id,
            workspace: parent.parent().unwrap().to_string_lossy().into(),
            created_at: chrono::Utc::now(),
            provider: "openai-compatible".into(),
            model: "test".into(),
            ..Header::default()
        },
    )
    .unwrap();
    store
        .append_custom_entry(
            "otto.task_spec",
            &serde_json::json!({"id": id, "name": "", "agent": "", "description": "legacy",
                "model": "test", "context": "fresh", "prompt": "work", "definition": null})
            .to_string(),
        )
        .unwrap();
    store
        .append_message(&Message {
            role: Role::Assistant,
            blocks: vec![Block::text("final answer")],
            finish_reason: Some(FinishReason::Stop),
            created_at: chrono::Utc::now(),
            ..Message::default()
        })
        .unwrap();
    store
        .append_custom_entry("otto.task_result", r#"{"status":"succeeded","error":""}"#)
        .unwrap();
    std::path::PathBuf::from(store.path())
}

#[test]
fn a_legacy_result_is_notified_once_keyed_by_its_task_result_entry() {
    let root = tempfile::tempdir().unwrap();
    let parent = parent(root.path());
    let parent_path = std::path::PathBuf::from(parent.path());
    let child_path = legacy_child(&parent_path, "t1");
    let (entries, _) = Store::read_entries(&child_path).unwrap();
    let result_entry = entries
        .iter()
        .find(|entry| {
            entry
                .custom
                .as_ref()
                .is_some_and(|custom| custom.custom_type == "otto.task_result")
        })
        .expect("result entry");
    let tasks = Tasks::new();
    let inbox = Inbox::default();
    let mut warnings = Vec::new();
    activate(&parent_path, &tasks, &inbox, &mut warnings);

    assert_eq!(tasks.get("t1").unwrap().status, TaskStatus::Succeeded);
    let queued = inbox.snapshot();
    assert_eq!(queued.len(), 1);
    let notification = &queued[0];
    assert_eq!(
        notification.id,
        format!("child-result:t1:{}", result_entry.id)
    );
    assert_eq!(notification.task_id, "t1");
    assert_eq!(notification.kind, Some(NotificationKind::Message));
    assert!(
        notification.text.starts_with(
            "Recovered task t1: succeeded. No execution was restarted. Inspect agent_status \
             and the saved transcript before resuming.\n"
        ),
        "{}",
        notification.text
    );
    assert!(
        notification.text.contains("final answer"),
        "{}",
        notification.text
    );
    // Complete coverage without diagnostics writes no summary line.
    assert_eq!(tasks.recovery_diagnostics(), Vec::<String>::new());
    assert!(
        warnings.is_empty(),
        "{}",
        String::from_utf8_lossy(&warnings)
    );
}

#[tokio::test]
async fn complete_coverage_with_an_admission_diagnostic_starts_with_the_summary_line() {
    let root = tempfile::tempdir().unwrap();
    let parent = Arc::new(parent(root.path()));
    let path = std::path::PathBuf::from(parent.path());
    let tasks = Tasks::new().with_admission_transcript(parent);
    let task = tasks
        .add(
            Task {
                description: "inspect the logs".into(),
                ..Task::default()
            },
            None,
            None,
        )
        .unwrap();
    tasks.persist_admission(&task).await.unwrap();

    let recovered = Tasks::new();
    let mut warnings = Vec::new();
    activate(&path, &recovered, &Inbox::default(), &mut warnings);

    let task = recovered.get("t1").unwrap();
    assert_eq!(task.status, TaskStatus::Unavailable);
    assert_eq!(task.description, "inspect the logs");
    let summary = "recovery coverage: complete with diagnostics; 1 recovered task snapshots; no execution restarted";
    let admission = "recovery: t1: durable admission has no usable child spec; execution unavailable; \
                     inspect original request and effects before constructing a replacement";
    assert_eq!(
        recovered.recovery_diagnostics(),
        vec![summary.to_owned(), admission.to_owned()]
    );
    assert_eq!(
        String::from_utf8(warnings).unwrap(),
        format!("warning: {summary}\nwarning: {admission}\n")
    );
}
