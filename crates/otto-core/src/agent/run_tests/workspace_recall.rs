//! Exercises the guarded handoff with the real run loop and fake providers/bindings.

use super::provider_hooks::ProviderHooks;
use super::*;
use crate::agent::context_report::{WorkspaceRecallSnapshot, WorkspaceRecallStatus};
use crate::agent::hooks::{Decision, Edit, Response as HookResponse};
use crate::agent::memory::render_memory_context;

const ID: &str = "workspace-rule";
const OLD_BODY: &str = "old revision body";
const NEW_BODY: &str = "new revision body";

fn record(revision: &str, body: &str) -> Record {
    Record {
        id: ID.into(),
        revision: Some(revision.into()),
        scope: Scope {
            namespace: "workspace".into(),
            id: "test-workspace".into(),
        },
        kind: "fact".into(),
        key: "fixture title".into(),
        text: body.into(),
        standing: false,
        topic: String::new(),
        in_project_file: false,
    }
}

struct ChangeMemory {
    memory: Arc<FakeMemory>,
    status: RecordStatus,
}

#[async_trait::async_trait]
impl ToolExecutor for ChangeMemory {
    fn definitions(&self) -> Vec<ToolDefinition> {
        EchoExecutor::default().definitions()
    }

    async fn execute(
        &self,
        call: crate::tool::ToolCall<'_>,
        control: &dyn OperationControl,
    ) -> crate::tool::ToolExecution {
        self.memory.set_records(vec![record("2", NEW_BODY)]);
        self.memory
            .set_status_at(ID, self.status.clone(), Some("2"));
        EchoExecutor::default().execute(call, control).await
    }
}

#[tokio::test]
async fn same_turn_update_hands_off_old_revision_body_and_update_notice() {
    let old = record("1", OLD_BODY);
    let memory = Arc::new(FakeMemory::with_records(vec![old.clone()]));
    let agent = Agent::new(
        FakeProvider::new(vec![
            Turn::tool_call("revise", r#"{"value":1}"#),
            Turn::text("done"),
        ]),
        ChangeMemory {
            memory: Arc::clone(&memory),
            status: RecordStatus::Active,
        },
        MemorySession::new(),
        Options {
            memory: Some(memory.clone()),
            ..options()
        },
    );
    let mut seen = Vec::new();
    agent
        .run(
            "review the workspace",
            &mut |event| {
                if matches!(event, Event::ProviderApiCall { .. }) {
                    seen.push(
                        agent
                            .workspace_recall_snapshot()
                            .expect("published at handoff"),
                    );
                }
            },
            &CancellationToken::new(),
        )
        .await
        .expect("run");

    let requests = agent.provider().normal_requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(seen.len(), 2);
    assert_eq!(memory.calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        *memory.queries.lock().expect("queries"),
        ["review the workspace"]
    );
    let recalled = render_memory_context(std::slice::from_ref(&old), None);
    let update = r#"<memory_retraction id="workspace-rule" revision="1" current_revision="2" reason="updated"/>"#;
    assert!(requests[0].messages.iter().any(|m| m.text() == recalled));
    assert!(
        requests[0]
            .messages
            .iter()
            .all(|m| !m.text().contains(update))
    );
    let second = requests[1]
        .messages
        .iter()
        .map(Message::text)
        .find(|text| text.starts_with(recalled.as_str()))
        .expect("second guarded handoff retains the original memory");
    assert!(second.contains(update));
    assert!(
        requests[1]
            .messages
            .iter()
            .all(|m| !m.text().contains(NEW_BODY))
    );

    for (snapshot, updated) in seen.iter().zip([false, true]) {
        assert_eq!(snapshot.status, WorkspaceRecallStatus::Returned);
        assert_eq!(snapshot.query.as_deref(), Some("review the workspace"));
        assert_eq!(snapshot.records.len(), 1);
        let item = &snapshot.records[0];
        assert_eq!(item.id, ID);
        assert_eq!(item.revision.as_deref(), Some("1"));
        assert_eq!(item.scope, old.scope);
        assert!(!item.standing);
        assert_eq!(item.sent, Some(true));
        assert_eq!(item.updated_notice, Some(updated));
        let debug = format!("{snapshot:?}");
        for private in ["review the workspace", OLD_BODY, NEW_BODY, "fixture title"] {
            assert!(!debug.contains(private));
        }
    }
    let report = agent.context_report();
    let report_json = serde_json::to_value(&report).expect("context report remains serializable");
    assert!(report_json.get("workspace_recall").is_none());
    assert!(report_json["last_sent"].get("recall").is_none());
    let sent = report.last_sent.expect("handoff");
    let memory = sent
        .sections
        .iter()
        .find(|s| s.kind == SectionKind::Memory)
        .expect("memory section");
    let snapshot = agent.workspace_recall_snapshot().expect("last handoff");
    assert!(Arc::ptr_eq(&snapshot, &seen[1]));
    assert_eq!(sent.sent_at, snapshot.sent_at);
    assert!(snapshot.position.is_some());
    assert_eq!(memory.items[0].position, snapshot.position);
    assert_eq!(memory.items[0].text, second);
}

#[tokio::test]
async fn lifecycle_filter_removes_body_but_not_returned_row() {
    let memory = Arc::new(FakeMemory::with_records(vec![record("1", OLD_BODY)]));
    let agent = Agent::new(
        FakeProvider::new(vec![
            Turn::tool_call("forget", r#"{"value":1}"#),
            Turn::text("done"),
        ]),
        ChangeMemory {
            memory: Arc::clone(&memory),
            status: RecordStatus::Forgotten,
        },
        MemorySession::new(),
        Options {
            memory: Some(memory),
            ..options()
        },
    );
    agent
        .run("review", &mut |_| {}, &CancellationToken::new())
        .await
        .expect("run");
    let snapshot = agent.workspace_recall_snapshot().expect("handoff");
    assert_eq!(snapshot.status, WorkspaceRecallStatus::Returned);
    assert_eq!(snapshot.records.len(), 1);
    assert_eq!(snapshot.records[0].revision.as_deref(), Some("1"));
    assert_eq!(snapshot.records[0].sent, Some(false));
    assert_eq!(snapshot.records[0].updated_notice, Some(false));
    let requests = agent.provider().normal_requests();
    assert!(
        requests[1]
            .messages
            .iter()
            .all(|m| !m.text().contains(OLD_BODY))
    );
    assert!(
        requests[1]
            .messages
            .iter()
            .any(|m| m.text().contains(r#"reason="forgotten""#))
    );
    assert!(
        snapshot.position.is_some(),
        "the retraction still has a position"
    );
}

fn assert_unverified(snapshot: &WorkspaceRecallSnapshot) {
    assert_eq!(snapshot.status, WorkspaceRecallStatus::Returned);
    assert_eq!(snapshot.records.len(), 1);
    assert_eq!(snapshot.records[0].sent, None);
    assert_eq!(snapshot.records[0].updated_notice, None);
    assert_eq!(snapshot.position, None);
}

#[tokio::test]
async fn a_hook_cannot_reassign_evidence_to_a_copy() {
    let old = record("1", OLD_BODY);
    let recalled = render_memory_context(std::slice::from_ref(&old), None);
    for rewrite in [false, true] {
        let copied = recalled.clone();
        let hook = ProviderHooks::answering(move |data| {
            let messages = data["messages"].as_array().expect("messages");
            let index_of = |text: &str| {
                messages
                    .iter()
                    .position(|m| m["blocks"][0]["text"].as_str() == Some(text))
                    .expect("test message")
            };
            let mut edits = vec![Edit {
                message: index_of("question"),
                block: 0,
                text: copied.clone(),
            }];
            if rewrite {
                edits.push(Edit {
                    message: index_of(&copied),
                    block: 0,
                    text: "hook rewrite".into(),
                });
            }
            Ok(HookResponse {
                edits: Some(edits),
                ..HookResponse::default()
            })
        });
        let agent = Agent::new(
            FakeProvider::new(vec![Turn::text("done")]),
            EchoExecutor::default(),
            MemorySession::new(),
            Options {
                memory: Some(Arc::new(FakeMemory::with_records(vec![old.clone()]))),
                hooks: Some(Arc::new(hook)),
                ..options()
            },
        );
        agent
            .run("question", &mut |_| {}, &CancellationToken::new())
            .await
            .expect("run");
        let request = &agent.provider().normal_requests()[0];
        assert_eq!(
            request
                .messages
                .iter()
                .filter(|m| m.text() == recalled)
                .count(),
            if rewrite { 1 } else { 2 }
        );
        assert_unverified(&agent.workspace_recall_snapshot().expect("handoff"));
        let sent = agent.context_report().last_sent.expect("sent");
        assert!(sent.sections.iter().all(|s| s.kind != SectionKind::Memory));
    }
}

#[tokio::test]
async fn the_final_guard_can_make_attribution_unknown() {
    // Build a synthetic contact fixture using the reserved example domain.
    let contact = ["fixture", "example.invalid"].join("@");
    let memory = Arc::new(FakeMemory::with_records(vec![record(
        "1",
        &format!("contact: {contact}"),
    )]));
    let secret = ["fixture", "private", "input"].join("-");
    let redactor = Redactor::new(std::slice::from_ref(&secret));
    let input = format!("review {secret}");
    let redacted = redactor.redact_string(&input);
    let agent = Agent::with_redactor(
        FakeProvider::new(vec![Turn::text("done")]),
        EchoExecutor::default(),
        MemorySession::new(),
        Options {
            memory: Some(memory.clone()),
            ..options()
        },
        redactor,
    );
    agent
        .run(&input, &mut |_| {}, &CancellationToken::new())
        .await
        .expect("run");
    let snapshot = agent.workspace_recall_snapshot().expect("handoff");
    assert_unverified(&snapshot);
    assert_ne!(redacted, input);
    assert_eq!(snapshot.query.as_deref(), Some(redacted.as_str()));
    assert_eq!(*memory.queries.lock().expect("queries"), [redacted]);
    let requests = agent.provider().normal_requests();
    assert!(
        requests[0]
            .messages
            .iter()
            .any(|m| m.text().contains("contact:"))
    );
    assert!(
        requests[0]
            .messages
            .iter()
            .all(|m| !m.text().contains(contact.as_str()))
    );
}

#[tokio::test]
async fn followup_without_recall_does_not_reuse_the_previous_return_list() {
    let inbox = Arc::new(Inbox::default());
    let memory = Arc::new(FakeMemory::with_records(vec![record("1", OLD_BODY)]));
    let agent = Agent::new(
        FakeProvider::new(vec![Turn::text("ok"), Turn::text("ok")]),
        EchoExecutor::default(),
        MemorySession::new(),
        Options {
            memory: Some(memory.clone()),
            mailbox: inbox.clone(),
            ..options()
        },
    );
    let cancel = CancellationToken::new();
    agent
        .run("question", &mut |_| {}, &cancel)
        .await
        .expect("run");
    assert_eq!(
        agent
            .workspace_recall_snapshot()
            .expect("handoff")
            .records
            .len(),
        1
    );
    inbox.push(Notification {
        task_id: "t1".into(),
        kind: Some(NotificationKind::TaskFinished),
        text: "child finished".into(),
        ..Notification::default()
    });
    agent
        .run_followup_with_system_context_control("", "", &mut |_| {}, &cancel)
        .await
        .expect("wake followup");
    let snapshot = agent.workspace_recall_snapshot().expect("handoff");
    assert_eq!(snapshot.status, WorkspaceRecallStatus::NotRun);
    assert!(snapshot.query.is_none() && snapshot.records.is_empty());
    assert_eq!(snapshot.position, None);
    assert_eq!(memory.calls.load(Ordering::SeqCst), 1);
    assert_eq!(agent.provider().normal_requests().len(), 2);
}

#[tokio::test]
async fn no_new_handoff_leaves_the_previous_evidence_in_place() {
    let before = AtomicUsize::new(0);
    let agent = Agent::new(
        FakeProvider::new(vec![Turn::text("done")]),
        EchoExecutor::default(),
        MemorySession::new(),
        Options {
            memory: Some(Arc::new(FakeMemory::with_records(vec![record(
                "1", OLD_BODY,
            )]))),
            hooks: Some(Arc::new(ProviderHooks::answering(move |_| {
                let deny = before.fetch_add(1, Ordering::SeqCst) > 0;
                Ok(HookResponse {
                    decision: deny.then_some(Decision::Deny),
                    ..HookResponse::default()
                })
            }))),
            ..options()
        },
    );
    let cancel = CancellationToken::new();
    assert!(agent.workspace_recall_snapshot().is_none());
    agent.run("first", &mut |_| {}, &cancel).await.expect("run");
    let snapshot = agent.workspace_recall_snapshot().expect("handoff");
    agent
        .run("denied", &mut |_| {}, &cancel)
        .await
        .expect_err("blocked by hook");
    assert!(Arc::ptr_eq(
        &snapshot,
        &agent.workspace_recall_snapshot().expect("original handoff")
    ));
    assert_eq!(agent.provider().normal_requests().len(), 1);
}

#[tokio::test]
async fn empty_failed_and_no_recall_are_distinct() {
    let cancel = CancellationToken::new();
    for (memory, status) in [
        (
            FakeMemory::with_records(Vec::new()),
            WorkspaceRecallStatus::Returned,
        ),
        (
            FakeMemory::failing("recall unavailable"),
            WorkspaceRecallStatus::Failed,
        ),
    ] {
        let memory = Arc::new(memory);
        let agent = Agent::new(
            FakeProvider::new(vec![Turn::text("ok"), Turn::text("ok")]),
            EchoExecutor::default(),
            MemorySession::new(),
            Options {
                memory: Some(memory.clone()),
                ..options()
            },
        );
        agent.run("query", &mut |_| {}, &cancel).await.expect("run");
        let snapshot = agent.workspace_recall_snapshot().expect("text handoff");
        assert_eq!(snapshot.status, status);
        assert_eq!(snapshot.query.as_deref(), Some("query"));
        assert!(snapshot.records.is_empty());
        assert_eq!(snapshot.position, None);
        agent
            .run_with_image(
                "",
                Some(Block::image("iVBORw0KGgo=", "image/png")),
                &mut |_| {},
                &cancel,
            )
            .await
            .expect("image-only turn");
        let snapshot = agent.workspace_recall_snapshot().expect("image handoff");
        assert_eq!(snapshot.status, WorkspaceRecallStatus::NotRun);
        assert_eq!(snapshot.query, None);
        assert!(snapshot.records.is_empty());
        assert_eq!(snapshot.position, None);
        assert_eq!(memory.calls.load(Ordering::SeqCst), 1);
    }
}
