//! Run tests: project memory records are sent as one `MEMORY.md` block.

use super::*;
use crate::agent::memory::{PROJECT_MEMORY_PREAMBLE, render_project_memory};
use crate::session::MemoryRecordRef;

const PATH: &str = "~/.otto/memory/workspaces/ws1/MEMORY.md";

fn project_record(id: &str, topic: &str, text: &str) -> Record {
    Record {
        id: id.into(),
        revision: Some("1".into()),
        scope: Scope {
            namespace: "workspace".into(),
            id: "ws1".into(),
        },
        kind: "fact".into(),
        key: id.into(),
        text: text.into(),
        standing: false,
        topic: topic.into(),
        in_project_file: true,
    }
}

fn request_text(provider: &FakeProvider, index: usize) -> String {
    provider.normal_requests()[index]
        .messages
        .iter()
        .map(Message::text)
        .collect::<Vec<_>>()
        .join("\n---\n")
}

/// Forgets `rec-b` in the shared memory binding when the tool runs.
struct ForgetB {
    memory: Arc<FakeMemory>,
}

#[async_trait::async_trait]
impl ToolExecutor for ForgetB {
    fn definitions(&self) -> Vec<ToolDefinition> {
        EchoExecutor::default().definitions()
    }

    async fn execute(
        &self,
        call: crate::tool::ToolCall<'_>,
        control: &dyn OperationControl,
    ) -> crate::tool::ToolExecution {
        self.memory.set_status("rec-b", RecordStatus::Forgotten);
        EchoExecutor::default().execute(call, control).await
    }
}

// Fails if the project records are rendered as `<memory>` lines, if the
// file text differs from the text sent, or if a sent record is missing from
// the persisted (id, revision) references.
#[tokio::test]
async fn project_records_are_sent_as_the_file_text_and_referenced() {
    let records = vec![
        project_record("rec-a", "fact", "first"),
        project_record("rec-b", "fact", "second"),
    ];
    let file = render_project_memory(&records.iter().collect::<Vec<_>>());
    let agent = Agent::new(
        FakeProvider::new(vec![Turn::text("ok")]),
        EchoExecutor::default(),
        MemorySession::new(),
        Options {
            memory: Some(Arc::new(FakeMemory::with_project(records, PATH, 0))),
            ..options()
        },
    );
    agent
        .run("hello", &mut |_| {}, &CancellationToken::new())
        .await
        .expect("run");
    let text = request_text(agent.provider(), 0);
    let preamble = PROJECT_MEMORY_PREAMBLE.replace("{path}", PATH);
    assert!(
        text.contains(&format!(
            "{preamble}<project_memory path=\"{PATH}\">\n{file}</project_memory>\n"
        )),
        "{text}"
    );
    assert!(!text.contains("<memory id="), "{text}");
    assert!(
        text.contains("- first (rec-a)\n- second (rec-b)\n"),
        "{text}"
    );
    let references = agent.session().memory_references();
    assert_eq!(
        references[0].records,
        vec![
            MemoryRecordRef {
                id: "rec-a".into(),
                revision: Some("1".into())
            },
            MemoryRecordRef {
                id: "rec-b".into(),
                revision: Some("1".into())
            },
        ]
    );
}

// Fails if the per-step refresh keeps a forgotten record in the project text.
#[tokio::test]
async fn a_forgotten_project_record_leaves_the_project_text_on_the_next_step() {
    let memory = Arc::new(FakeMemory::with_project(
        vec![
            project_record("rec-a", "fact", "first"),
            project_record("rec-b", "fact", "second"),
        ],
        PATH,
        0,
    ));
    let agent = Agent::new(
        FakeProvider::new(vec![
            Turn::tool_call("c1", r#"{"value":1}"#),
            Turn::text("done"),
        ]),
        ForgetB {
            memory: memory.clone(),
        },
        MemorySession::new(),
        Options {
            memory: Some(memory.clone()),
            ..options()
        },
    );
    agent
        .run("hello", &mut |_| {}, &CancellationToken::new())
        .await
        .expect("run");
    let first = request_text(agent.provider(), 0);
    assert!(first.contains("- second (rec-b)\n"), "{first}");
    let second = request_text(agent.provider(), 1);
    assert!(second.contains("- first (rec-a)\n"), "{second}");
    assert!(!second.contains("- second (rec-b)"), "{second}");
    assert!(second.contains("</project_memory>"), "{second}");
}

// Fails if omitted project records are recalled or the notice is missing.
#[tokio::test]
async fn omitted_project_records_are_reported_and_not_referenced() {
    let memory = Arc::new(FakeMemory::with_project(
        vec![project_record("rec-a", "fact", "first")],
        PATH,
        2,
    ));
    let agent = Agent::new(
        FakeProvider::new(vec![Turn::text("ok")]),
        EchoExecutor::default(),
        MemorySession::new(),
        Options {
            memory: Some(memory),
            ..options()
        },
    );
    agent
        .run("hello", &mut |_| {}, &CancellationToken::new())
        .await
        .expect("run");
    let text = request_text(agent.provider(), 0);
    assert!(
        text.contains(
            "</project_memory>\nProject records not sent because of the recall token budget: 2.\n"
        ),
        "{text}"
    );
    let references = agent.session().memory_references();
    assert_eq!(references[0].records.len(), 1);
    assert_eq!(references[0].records[0].id, "rec-a");
}

// Fails if a standing record that is also in the project file is returned
// twice, is missing from the standing block, or is missing from the project
// block.
#[tokio::test]
async fn a_standing_record_in_the_project_file_is_referenced_once_and_sent_twice() {
    let mut standing = project_record("rec-s", "fact", "override rule");
    standing.standing = true;
    let memory = FakeMemory::with_project(
        vec![standing, project_record("rec-p", "fact", "plain")],
        PATH,
        0,
    );
    let agent = Agent::new(
        FakeProvider::new(vec![Turn::text("ok")]),
        EchoExecutor::default(),
        MemorySession::new(),
        Options {
            memory: Some(Arc::new(memory)),
            ..options()
        },
    );
    agent
        .run("hello", &mut |_| {}, &CancellationToken::new())
        .await
        .expect("run");
    let text = request_text(agent.provider(), 0);
    assert!(text.contains("<memory id=\"rec-s\""), "{text}");
    assert!(
        text.contains("- override rule (rec-s)\n- plain (rec-p)\n"),
        "{text}"
    );
    let references = agent.session().memory_references();
    let mut ids: Vec<_> = references[0]
        .records
        .iter()
        .map(|record| record.id.as_str())
        .collect();
    ids.sort_unstable();
    assert_eq!(ids, ["rec-p", "rec-s"]);
}
