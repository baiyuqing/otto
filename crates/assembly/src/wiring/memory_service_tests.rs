//! The memory seam over a neutral service: the host recall budget at its
//! exact boundary, the observing flag, the lifecycle capability gate, the
//! error kind mapping, the workspace scope override check, the turn text
//! split at a character boundary, and the kind of the child mailbox notice.

use super::selected_memory_tests::{RecallOnly, context, grant};
use super::*;
use otto_agent::memory::{MemoryErrorKind, MemoryRecall, RecallRequest, RecordStatus};
use otto_core::memory as port;

fn binding(client: Arc<otto_memory::client::Client>, observes: bool) -> ServiceBinding {
    ServiceBinding {
        client,
        context: context(),
        observes,
        closed: AtomicBool::new(false),
    }
}

fn recall_only() -> ServiceBinding {
    let client =
        otto_memory::client::Client::new(Arc::new(RecallOnly::default()), grant()).unwrap();
    binding(Arc::new(client), false)
}

async fn recall(binding: &ServiceBinding, token_budget: i64) -> otto_agent::memory::RecallResult {
    binding
        .recall(
            &RecallRequest {
                query: "context".into(),
                limit: 4,
                token_budget,
            },
            &CancellationToken::new(),
        )
        .await
        .unwrap()
}

/// The rendered context of the admitted records may be exactly the budget;
/// one byte less admits nothing.
#[tokio::test]
async fn a_record_whose_rendered_context_equals_the_budget_is_admitted() {
    let binding = recall_only();
    let full = recall(&binding, 1000).await;
    assert_eq!(full.records.len(), 1);
    let rendered = otto_agent::memory::render_memory_context(&full.records).len();
    assert_eq!(full.used_tokens, rendered as i64);

    let exact = recall(&binding, rendered as i64).await;
    assert_eq!(exact.records.len(), 1);
    assert_eq!(exact.records[0].text, "Useful context");
    assert_eq!(exact.used_tokens, rendered as i64);

    let short = recall(&binding, rendered as i64 - 1).await;
    assert!(short.records.is_empty());
    assert_eq!(short.used_tokens, 0);
}

#[test]
fn the_binding_reports_whether_it_observes_turns() {
    let client = Arc::new(
        otto_memory::client::Client::new(Arc::new(RecallOnly::default()), grant()).unwrap(),
    );
    assert!(binding(Arc::clone(&client), true).observes_turns());
    assert!(!binding(client, false).observes_turns());
}

/// A service without the `lifecycle` capability is answered `Unknown`
/// before the client is asked, so even a cancelled call succeeds.
#[tokio::test]
async fn an_undeclared_lifecycle_answers_unknown_without_admitting_the_call() {
    let binding = recall_only();
    let cancel = CancellationToken::new();
    cancel.cancel();
    let got = binding
        .lifecycle(&["a".to_string(), "b".to_string()], &cancel)
        .await
        .expect("no service call is made");
    let statuses: Vec<(&str, RecordStatus)> = got
        .iter()
        .map(|entry| (entry.id.as_str(), entry.status.clone()))
        .collect();
    assert_eq!(
        statuses,
        [("a", RecordStatus::Unknown), ("b", RecordStatus::Unknown)]
    );
}

#[test]
fn port_errors_map_to_the_agent_error_kinds() {
    let canceled = lifecycle::agent_memory_error(port::Error::new(port::ErrorKind::Canceled));
    assert_eq!(canceled.kind, MemoryErrorKind::Cancelled);
    assert_eq!(
        canceled.to_string(),
        port::Error::new(port::ErrorKind::Canceled).to_string()
    );
    for kind in [
        port::ErrorKind::Unavailable,
        port::ErrorKind::Unsupported,
        port::ErrorKind::Closed,
    ] {
        assert_eq!(
            lifecycle::agent_memory_error(port::Error::new(kind)).kind,
            MemoryErrorKind::Failure,
            "{kind:?}"
        );
    }
    let timeout = port::Error {
        diagnostic: Some(port::ErrorDiagnostic::Timeout),
        ..port::Error::new(port::ErrorKind::Canceled)
    };
    assert_eq!(
        lifecycle::agent_memory_error(timeout).kind,
        MemoryErrorKind::Timeout
    );
    let cancelled = port::Error {
        diagnostic: Some(port::ErrorDiagnostic::Cancelled),
        ..port::Error::new(port::ErrorKind::Unavailable)
    };
    assert_eq!(
        lifecycle::agent_memory_error(cancelled).kind,
        MemoryErrorKind::Cancelled
    );
}

/// A configured id equal to the stored identity is accepted; a different one
/// is a conflict.
#[test]
fn a_configured_workspace_id_must_match_the_stored_identity() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = std::fs::canonicalize(dir.path()).unwrap();
    let path = workspace.to_str().unwrap().to_string();
    let identity = otto_workspace::identity::initialize(&workspace, "").unwrap();
    let config = |id: &str| MemoryRuntime {
        workspace_ids: std::collections::HashMap::from([(path.clone(), id.to_string())]),
        ..MemoryRuntime::default()
    };

    let matching = workspace_memory_scope(&config(&identity.memory_scope), &path).unwrap();
    assert_eq!(
        matching,
        new_workspace_scope(&path, &identity.memory_scope).unwrap()
    );

    let error = workspace_memory_scope(&config("another-memory-scope"), &path).unwrap_err();
    assert_eq!(
        error,
        "workspace identity conflicts with memory.workspace_ids"
    );
}

/// A cut that lands inside a multi-byte character moves back to the start of
/// that character, so every part stays within `MAX_CONTENT_BYTES`.
#[test]
fn turn_text_is_split_before_a_character_that_crosses_the_limit() {
    let text = format!("a{}", "é".repeat(5000));
    assert_eq!(text.len(), 10_001);
    let turn = serde_json::json!({"messages": [
        {"role": "user", "blocks": [{"type": "text", "text": text}]}
    ]});
    let observations = turn_observation::turn_observations("op_1", &turn);
    let parts: Vec<String> = observations
        .iter()
        .map(|observation| match &observation.content {
            port::Content::Text(text) => text.clone(),
            port::Content::Resource { .. } => panic!("resource content"),
        })
        .collect();
    assert_eq!(parts, [format!("a{}", "é".repeat(4095)), "é".repeat(905)]);
    assert_eq!(parts[0].len(), port::MAX_CONTENT_BYTES - 1);
    let ids: Vec<&str> = observations
        .iter()
        .map(|observation| observation.event_id.as_str())
        .collect();
    assert_eq!(ids, ["op_1:0:0:0", "op_1:0:0:1"]);
}

#[test]
fn the_corrupt_sidecar_notice_is_a_message() {
    let dir = tempfile::tempdir().expect("dir");
    let transcript = dir.path().join("t1-child.jsonl");
    std::fs::write(&transcript, "").expect("transcript file");
    let sidecar = otto_session::transcript_sidecar_path(&transcript, "inbox.json");
    std::fs::write(&sidecar, "not json").expect("corrupt sidecar");

    let mailbox = child_mailbox()(transcript.to_str().expect("utf-8 path"));

    let notices = mailbox.snapshot();
    assert_eq!(notices.len(), 1);
    assert_eq!(
        notices[0].kind,
        Some(otto_core::inbox::NotificationKind::Message)
    );
    assert!(notices[0].text.starts_with("[parent-message] "));
}
