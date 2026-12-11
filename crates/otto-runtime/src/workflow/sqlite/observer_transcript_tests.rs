use super::*;
use crate::subagent::tasks::observed::ObserverEntryKind;
use otto_core::model::{Block, BlockType, FinishReason, Message, Role};
use otto_core::session::Header;
use otto_storage::Connection;
use std::path::PathBuf;
use tempfile::TempDir;

struct Fixture {
    _directory: TempDir,
    db: PathBuf,
    root: PathBuf,
    workspace: PathBuf,
    key: String,
    connection: Connection,
}

fn fixture() -> Fixture {
    let directory = tempfile::tempdir().unwrap();
    let db = directory.path().join("workflows.db");
    let workspace = directory.path().join("workspace");
    std::fs::create_dir(&workspace).unwrap();
    let connection = Connection::open(&db).unwrap();
    connection
        .execute_batch(
            "CREATE TABLE workflow_runs(id TEXT PRIMARY KEY,workspace TEXT);
             CREATE TABLE workflow_steps(run_id TEXT,id TEXT,kind TEXT,attempt INTEGER);
             CREATE TABLE workflow_attempts(run_id TEXT,step_id TEXT,attempt INTEGER,transcript_path TEXT,
                PRIMARY KEY(run_id,step_id,attempt));",
        )
        .unwrap();
    connection
        .execute(
            "INSERT INTO workflow_runs VALUES('run',?1),('theirs','/elsewhere')",
            params![workspace.to_string_lossy().into_owned()],
        )
        .unwrap();
    connection
        .execute_batch(
            "INSERT INTO workflow_steps VALUES('run','s','agent',2),('run','ask','approval',1),
             ('run','fresh','agent',0),('theirs','t','agent',1)",
        )
        .unwrap();
    let key = otto_session::workspace_key(&workspace).unwrap();
    Fixture {
        root: directory.path().join(SESSIONS_DIR),
        _directory: directory,
        db,
        workspace,
        key,
        connection,
    }
}

impl Fixture {
    fn directory(&self, step: &str, attempt: u32) -> PathBuf {
        self.root
            .join("run")
            .join(step)
            .join(attempt.to_string())
            .join(&self.key)
    }

    /// Writes `bytes` where the attempt writer would and records the path.
    fn place(&self, step: &str, attempt: u32, name: &str, bytes: &[u8]) -> PathBuf {
        let directory = self.directory(step, attempt);
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join(name);
        std::fs::write(&path, bytes).unwrap();
        self.record(step, attempt, &path.to_string_lossy());
        path
    }

    fn record(&self, step: &str, attempt: u32, stored: &str) {
        self.connection
            .execute(
                "INSERT OR REPLACE INTO workflow_attempts VALUES('run',?1,?2,?3)",
                params![step, attempt, stored],
            )
            .unwrap();
    }

    fn read(&self, step: &str, attempt: Option<u32>) -> Option<StepTranscript> {
        transcript(
            &self.db,
            &self.workspace.to_string_lossy(),
            "run",
            step,
            attempt,
            None,
        )
        .unwrap()
    }
}

/// Session file bytes produced by the real session store.
fn session_bytes(messages: &[Message]) -> Vec<u8> {
    let scratch = tempfile::tempdir().unwrap();
    let parent = scratch.path().join("parent.jsonl");
    let store = otto_session::Store::create_child_lazy(
        &parent,
        "fixture",
        Header {
            id: "fixture".into(),
            workspace: scratch.path().to_string_lossy().into_owned(),
            provider: "openai-compatible".into(),
            model: "fixture".into(),
            created_at: chrono::Utc::now(),
            ..Default::default()
        },
    )
    .unwrap();
    for message in messages {
        store.append_message(message).unwrap();
    }
    std::fs::read(store.path()).unwrap()
}

fn message(role: Role, second: i64, blocks: Vec<Block>, finish: Option<FinishReason>) -> Message {
    Message {
        role,
        created_at: chrono::DateTime::from_timestamp(1_793_750_400 + second, 0).unwrap(),
        blocks,
        finish_reason: finish,
        ..Default::default()
    }
}

fn conversation() -> Vec<u8> {
    let call = Block {
        block_type: BlockType::ToolCall,
        tool_call_id: "call-1".into(),
        tool_name: "read".into(),
        arguments: Some(
            serde_json::value::RawValue::from_string(r#"{"path":"a.txt"}"#.into()).unwrap(),
        ),
        ..Default::default()
    };
    let result = Block {
        block_type: BlockType::ToolResult,
        tool_call_id: "call-1".into(),
        tool_name: "read".into(),
        text: "file contents".into(),
        ..Default::default()
    };
    session_bytes(&[
        message(Role::User, 0, vec![Block::text("private prompt")], None),
        message(
            Role::Assistant,
            1,
            vec![call],
            Some(FinishReason::ToolCalls),
        ),
        message(Role::Tool, 2, vec![result], None),
        message(
            Role::Assistant,
            3,
            vec![Block::text("final answer")],
            Some(FinishReason::Stop),
        ),
    ])
}

#[test]
fn available_transcript_projects_assistant_text_and_tool_output_without_prompts() {
    let fixture = fixture();
    fixture.place("s", 2, "abc_1-2.jsonl", &conversation());
    let found = fixture.read("s", None).unwrap();
    assert_eq!(found.attempt, 2);
    assert_eq!(found.state, TranscriptState::Available);
    assert!(!found.truncated);
    let tool = found
        .entries
        .iter()
        .find(|entry| entry.kind == ObserverEntryKind::Tool)
        .unwrap();
    assert_eq!(tool.tool_name, "read");
    assert_eq!(tool.tool_output, "file contents");
    assert!(tool.tool_done);
    assert!(
        found
            .entries
            .iter()
            .any(|entry| entry.text == "final answer")
    );
    assert!(
        !serde_json::to_string(&found)
            .unwrap()
            .contains("private prompt")
    );
    assert!(
        !serde_json::to_string(&found)
            .unwrap()
            .contains(SESSIONS_DIR)
    );
}

#[test]
fn partial_last_line_is_ignored() {
    let fixture = fixture();
    let mut bytes = conversation();
    bytes.extend_from_slice(br#"{"type":"message","id":"zz","par"#);
    fixture.place("s", 2, "a.jsonl", &bytes);
    let found = fixture.read("s", None).unwrap();
    assert_eq!(found.state, TranscriptState::Available);
    assert!(
        found
            .entries
            .iter()
            .any(|entry| entry.text == "final answer")
    );
}

#[test]
fn explicit_attempt_selects_an_earlier_attempt() {
    let fixture = fixture();
    let first = session_bytes(&[
        message(Role::User, 0, vec![Block::text("go")], None),
        message(
            Role::Assistant,
            1,
            vec![Block::text("first try")],
            Some(FinishReason::Stop),
        ),
    ]);
    fixture.place("s", 1, "a.jsonl", &first);
    fixture.place("s", 2, "b.jsonl", &conversation());
    let earlier = fixture.read("s", Some(1)).unwrap();
    assert_eq!(earlier.attempt, 1);
    assert!(
        earlier
            .entries
            .iter()
            .any(|entry| entry.text == "first try")
    );
    let current = fixture.read("s", None).unwrap();
    assert!(
        current
            .entries
            .iter()
            .any(|entry| entry.text == "final answer")
    );
}

#[test]
fn absent_rows_and_foreign_runs_are_none() {
    let fixture = fixture();
    fixture.place("s", 2, "a.jsonl", &conversation());
    assert!(fixture.read("s", Some(3)).is_none());
    assert!(fixture.read("s", Some(0)).is_none());
    assert!(fixture.read("ask", None).is_none());
    assert!(fixture.read("fresh", None).is_none());
    assert!(fixture.read("unknown", None).is_none());
    let workspace = fixture.workspace.to_string_lossy().into_owned();
    assert!(
        transcript(&fixture.db, &workspace, "theirs", "t", None, None)
            .unwrap()
            .is_none()
    );
    assert!(
        transcript(&fixture.db, "/elsewhere", "run", "s", None, None)
            .unwrap()
            .is_none()
    );
    let absent = fixture.db.with_file_name("none").join("workflows.db");
    assert!(
        transcript(&absent, &workspace, "run", "s", None, None)
            .unwrap()
            .is_none()
    );
}

fn assert_missing(fixture: &Fixture) {
    let found = fixture.read("s", None).unwrap();
    assert_eq!(found.state, TranscriptState::Missing);
    assert!(found.entries.is_empty());
}

#[test]
fn absent_file_and_absent_sessions_root_are_missing() {
    let fixture = fixture();
    fixture.record(
        "s",
        2,
        &fixture.directory("s", 2).join("a.jsonl").to_string_lossy(),
    );
    assert_missing(&fixture);
}

#[test]
fn symlinked_file_or_directory_component_is_missing() {
    let fixture = fixture();
    let outside = tempfile::tempdir().unwrap();
    let target = outside.path().join("real.jsonl");
    std::fs::write(&target, conversation()).unwrap();
    let directory = fixture.directory("s", 2);
    std::fs::create_dir_all(&directory).unwrap();
    let link = directory.join("a.jsonl");
    std::os::unix::fs::symlink(&target, &link).unwrap();
    fixture.record("s", 2, &link.to_string_lossy());
    assert_missing(&fixture);

    std::fs::remove_file(&link).unwrap();
    std::fs::remove_dir(&directory).unwrap();
    // The step directory is a link to a directory that holds a valid file.
    let real = outside.path().join("step");
    let inner = real.join("2").join(&fixture.key);
    std::fs::create_dir_all(&inner).unwrap();
    std::fs::write(inner.join("a.jsonl"), conversation()).unwrap();
    let step_dir = fixture.root.join("run").join("s");
    std::fs::remove_dir_all(&step_dir).unwrap();
    std::os::unix::fs::symlink(&real, &step_dir).unwrap();
    fixture.record("s", 2, &directory.join("a.jsonl").to_string_lossy());
    assert_missing(&fixture);
}

#[test]
fn stored_path_outside_the_recomputed_directory_is_missing() {
    let fixture = fixture();
    let outside = tempfile::tempdir().unwrap();
    let foreign = outside.path().join("a.jsonl");
    std::fs::write(&foreign, conversation()).unwrap();
    fixture.record("s", 2, &foreign.to_string_lossy());
    assert_missing(&fixture);
    // Same file name, different attempt directory.
    let other = fixture.directory("s", 1);
    std::fs::create_dir_all(&other).unwrap();
    std::fs::write(other.join("a.jsonl"), conversation()).unwrap();
    fixture.record("s", 2, &other.join("a.jsonl").to_string_lossy());
    assert_missing(&fixture);
}

#[test]
fn bad_file_names_are_missing() {
    let fixture = fixture();
    for name in ["a.txt", "a b.jsonl", ".jsonl", "..jsonl"] {
        fixture.place("s", 2, name, &conversation());
        assert_missing(&fixture);
    }
    let long = format!("{}.jsonl", "a".repeat(129));
    fixture.place("s", 2, &long, &conversation());
    assert_missing(&fixture);
}

#[test]
fn oversized_and_undecodable_files_are_missing() {
    let fixture = fixture();
    let mut big = conversation();
    big.resize(16 * 1024 * 1024 + 1, b'\n');
    fixture.place("s", 2, "a.jsonl", &big);
    assert_missing(&fixture);
    fixture.place("s", 2, "a.jsonl", b"not a session\n");
    assert_missing(&fixture);
    fixture.place("s", 2, "a.jsonl", b"");
    assert_missing(&fixture);
}

#[test]
fn encrypted_file_names_are_read_only_through_a_session_repository() {
    let fixture = fixture();
    // Without a repository, a `.jsonl.ottoenc` file is never parsed as
    // plaintext, even when it holds plaintext records.
    fixture.place("s", 2, "a.jsonl.ottoenc", &conversation());
    assert_missing(&fixture);
    for name in [".jsonl.ottoenc", "a b.jsonl.ottoenc", "a.jsonl.jsonl"] {
        fixture.place("s", 2, name, &conversation());
        assert_missing(&fixture);
    }
}
