//! Read-only scanning of a session's child transcripts for interrupted
//! sub-agent tasks, and marking one interrupted.
//!
//! A sub-agent task is interrupted when its transcript has an `otto.task_spec`
//! entry but no `otto.task_result` entry: the process that ran it stopped
//! before the child reached a terminal status. [`scan`] never repairs or
//! writes anything; `mark_interrupted` opens the transcript for writing,
//! which repairs any dangling tool call the same way any other open does, and
//! appends the terminal `otto.task_result` entry itself.

use std::path::{Path, PathBuf};

mod inventory;
pub(crate) use inventory::open_validated;
pub use inventory::{inventory, inventory_with};

use otto_core::model::{Message, Role};
use otto_transcript::context::pending_tool_calls;

pub(crate) use otto_session::UnansweredCall;
use otto_session::unanswered_calls_from;

use super::runner::{
    TASK_RESULT_CUSTOM_TYPE, TASK_SPEC_CUSTOM_TYPE, TaskResultData, TaskSpecData,
    TaskSpecDefinition,
};

/// The `otto.task_result` status `mark_interrupted` records.
pub const INTERRUPTED_STATUS: &str = "interrupted";

/// One child transcript's state, read back from its `otto.task_spec` entry
/// and, if present, its `otto.task_result` entry.
#[derive(Debug, Clone)]
pub struct ChildRecord {
    pub path: PathBuf,
    pub(crate) evidence: Option<std::sync::Arc<inventory::Evidence>>,
    pub task_id: String,
    pub attempt_id: String,
    pub name: String,
    /// The definition name, empty for the default sub-agent.
    pub agent: String,
    pub description: String,
    pub prompt: String,
    pub model: String,
    pub model_source: super::tasks::ModelSource,
    pub context: String,
    /// `pub(crate)`: [`TaskSpecDefinition`] itself is `pub(crate)`, and
    /// nothing outside the `otto-controller` crate reads this field.
    pub(crate) definition: Option<TaskSpecDefinition>,
    /// Whether a user message with text equal to `prompt` exists in the
    /// transcript: the child agent ran at least once.
    pub started: bool,
    pub unanswered: Vec<UnansweredCall>,
    pub last_assistant_text: String,
    /// Latest attempt's terminal result. Unrelated custom entries do not
    /// change it; subsequent messages or an explicit attempt entry do.
    pub final_status: Option<String>,
}

/// Scans every `*.jsonl` file directly in `children_dir` for one with an
/// `otto.task_spec` entry, ordered by task counter. A missing directory
/// yields no records. A file that does not decode, or carries no
/// `otto.task_spec` entry, is skipped. Never repairs or writes.
pub fn scan(children_dir: &Path) -> Vec<ChildRecord> {
    scan_with(children_dir, None)
}

/// [`scan`] of the child transcripts `sessions` writes, such as encrypted
/// `*.jsonl.ottoenc` files. `None` reads plaintext `*.jsonl` files.
pub fn scan_with(
    children_dir: &Path,
    sessions: Option<&dyn otto_session::SessionRepository>,
) -> Vec<ChildRecord> {
    let Ok(entries) = std::fs::read_dir(children_dir) else {
        return Vec::new();
    };
    let suffix = transcript_suffix(sessions);
    let mut records: Vec<ChildRecord> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.ends_with(suffix))
        })
        .filter_map(|path| scan_one(&path, sessions))
        .collect();
    records.sort_by_key(|record| task_counter(&record.task_id));
    records
}

/// The file-name suffix of the child transcripts `sessions` writes.
pub fn transcript_suffix(sessions: Option<&dyn otto_session::SessionRepository>) -> &'static str {
    sessions.map_or(otto_session::PLAINTEXT_TRANSCRIPT_SUFFIX, |sessions| {
        sessions.transcript_suffix()
    })
}

/// The Pi JSONL of the child transcript `path` from its file `bytes`.
pub fn transcript_jsonl<'a>(
    sessions: Option<&dyn otto_session::SessionRepository>,
    path: &Path,
    bytes: &'a [u8],
) -> Result<std::borrow::Cow<'a, [u8]>, String> {
    match sessions {
        Some(sessions) => sessions.transcript_jsonl(path, bytes),
        None => Ok(std::borrow::Cow::Borrowed(bytes)),
    }
}

/// The numeric part of a `t<n>` task id, `0` for anything else, only used to
/// order [`scan`]'s results.
fn task_counter(id: &str) -> u64 {
    id.strip_prefix('t')
        .and_then(|rest| rest.parse().ok())
        .unwrap_or(0)
}

fn scan_one(
    path: &Path,
    sessions: Option<&dyn otto_session::SessionRepository>,
) -> Option<ChildRecord> {
    let (raw_entries, messages) = read_transcript(sessions, path).ok()?;
    record_from_entries(path, &raw_entries, &messages)
}

/// The entries and messages of the transcript `path`, read through
/// `sessions`; `None` reads a plaintext `*.jsonl` transcript.
pub(crate) fn read_transcript(
    sessions: Option<&dyn otto_session::SessionRepository>,
    path: &Path,
) -> Result<
    (
        Vec<otto_transcript::PiEntry>,
        Vec<otto_core::model::Message>,
    ),
    String,
> {
    match sessions {
        Some(sessions) => sessions.read_transcript(path),
        None => otto_session::Store::read_entries(path).map_err(|error| error.to_string()),
    }
}

fn record_from_entries(
    path: &Path,
    raw_entries: &[otto_transcript::pi::PiEntry],
    messages: &[Message],
) -> Option<ChildRecord> {
    let mut spec: Option<TaskSpecData> = None;
    for entry in raw_entries {
        let Some(custom) = entry.custom.as_ref() else {
            continue;
        };
        if custom.custom_type != TASK_SPEC_CUSTOM_TYPE {
            continue;
        }
        let Some(data) = custom.data.as_ref() else {
            continue;
        };
        spec = serde_json::from_str(data.get()).ok();
    }
    let spec = spec?;

    // Non-lifecycle custom entries (memory receipts, compaction metadata)
    // must not erase a terminal result. A message or explicit new attempt
    // after a result does start a new unfinished attempt.
    let final_status = raw_entries
        .iter()
        .rev()
        .find(|entry| {
            entry.message.is_some()
                || entry.custom.as_ref().is_some_and(|custom| {
                    matches!(
                        custom.custom_type.as_str(),
                        TASK_RESULT_CUSTOM_TYPE | "otto.task_attempt"
                    )
                })
        })
        .and_then(|entry| {
            let custom = entry.custom.as_ref()?;
            if custom.custom_type != TASK_RESULT_CUSTOM_TYPE {
                return None;
            }
            let result_json = custom.data.as_ref()?;
            serde_json::from_str::<serde_json::Value>(result_json.get())
                .ok()?
                .get("status")?
                .as_str()
                .map(str::to_string)
        });

    let started = messages
        .iter()
        .any(|message| message.role == Role::User && message.text() == spec.prompt);

    let unanswered = unanswered_calls_from(&pending_tool_calls(messages).unwrap_or_default());

    let last_assistant_text = messages
        .iter()
        .rev()
        .find(|message| message.role == Role::Assistant)
        .map(Message::text)
        .unwrap_or_default();

    Some(ChildRecord {
        path: path.to_path_buf(),
        evidence: None,
        task_id: spec.id,
        attempt_id: raw_entries
            .iter()
            .rev()
            .filter_map(|entry| entry.custom.as_ref())
            .find(|custom| custom.custom_type == "otto.task_attempt")
            .and_then(|custom| custom.data.as_ref())
            .and_then(|data| serde_json::from_str::<serde_json::Value>(data.get()).ok())
            .and_then(|data| {
                data.get("attemptId")
                    .and_then(|value| value.as_str())
                    .map(str::to_owned)
            })
            .unwrap_or_default(),
        name: spec.name,
        agent: if spec.agent.is_empty() {
            spec.definition
                .as_ref()
                .map_or_else(String::new, |definition| definition.name.clone())
        } else {
            spec.agent
        },
        description: spec.description,
        prompt: spec.prompt,
        model: spec.model,
        model_source: spec.model_source,
        context: spec.context,
        definition: spec.definition,
        started,
        unanswered,
        last_assistant_text,
        final_status,
    })
}

/// Opens `path` for writing, which repairs any dangling tool call by
/// appending a stand-in tool result, and appends an `otto.task_result` entry
/// with status [`INTERRUPTED_STATUS`] and an empty error. The child is read
/// and opened through `sessions`; `None` handles a plaintext `*.jsonl` child.
pub(crate) fn mark_interrupted(
    path: &Path,
    sessions: Option<&dyn otto_session::SessionRepository>,
) -> Result<(), String> {
    let parent = otto_session::transcript_path_for_stem(
        path.parent().ok_or("child has no parent directory")?,
        transcript_suffix(sessions),
    );
    let record = inventory_with(&parent, sessions)
        .records
        .into_iter()
        .find(|record| record.path == path)
        .ok_or("child unavailable in validated inventory")?;
    mark_interrupted_with_writer(&record, None, sessions)
}

pub(crate) fn mark_interrupted_with_writer(
    record: &ChildRecord,
    writer: Option<std::sync::Arc<dyn otto_session::WriterOwnership>>,
    sessions: Option<&dyn otto_session::SessionRepository>,
) -> Result<(), String> {
    if let Some(writer) = &writer {
        writer.check()?;
    }
    let store = inventory::open_validated(record, sessions)?;
    if let Some(writer) = writer {
        store.set_lease_check(writer);
    }
    let result_json = serde_json::to_string(&TaskResultData {
        status: INTERRUPTED_STATUS,
        error: "",
    })
    .map_err(|error| error.to_string())?;
    store
        .append_custom_entry(TASK_RESULT_CUSTOM_TYPE, &result_json)
        .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use otto_core::model::{Block, BlockType, FinishReason};
    use otto_session::Store;

    /// A lazy child transcript at `<parent without .jsonl>/<task_id>-child.jsonl`,
    /// matching the file [`super::super::runner::spawn`] creates.
    fn child_store(parent: &Path, task_id: &str) -> (Store, PathBuf) {
        let name = format!("{task_id}-child");
        let store = Store::create_child_lazy(
            parent,
            &name,
            crate::doubles::header("child", parent.parent().expect("dir")),
        )
        .expect("child store");
        let path = Store::child_path(parent, &name);
        (store, path)
    }

    fn task_spec_json(id: &str, name: &str, prompt: &str) -> String {
        serde_json::json!({
            "id": id,
            "name": name,
            "description": "",
            "model": "test-model",
            "context": "fresh",
            "prompt": prompt,
            "definition": null,
        })
        .to_string()
    }

    fn task_result_json(status: &str) -> String {
        serde_json::json!({"status": status, "error": ""}).to_string()
    }

    fn user(text: &str) -> Message {
        Message {
            role: Role::User,
            blocks: vec![Block::text(text)],
            created_at: Utc::now(),
            ..Message::default()
        }
    }

    fn assistant(text: &str) -> Message {
        Message {
            role: Role::Assistant,
            blocks: vec![Block::text(text)],
            finish_reason: Some(FinishReason::Stop),
            created_at: Utc::now(),
            ..Message::default()
        }
    }

    fn tool_calls(calls: &[(&str, &str)]) -> Message {
        Message {
            role: Role::Assistant,
            blocks: calls
                .iter()
                .map(|(id, name)| Block {
                    block_type: BlockType::ToolCall,
                    tool_call_id: (*id).into(),
                    tool_name: (*name).into(),
                    arguments: Some(
                        serde_json::value::RawValue::from_string("{}".into()).expect("valid JSON"),
                    ),
                    ..Block::default()
                })
                .collect(),
            finish_reason: Some(FinishReason::ToolCalls),
            created_at: Utc::now(),
            ..Message::default()
        }
    }

    fn tool_result(id: &str, name: &str, text: &str) -> Message {
        Message {
            role: Role::Tool,
            blocks: vec![Block {
                block_type: BlockType::ToolResult,
                text: text.into(),
                tool_call_id: id.into(),
                tool_name: name.into(),
                ..Block::default()
            }],
            created_at: Utc::now(),
            ..Message::default()
        }
    }

    fn children_dir(parent: &Path) -> PathBuf {
        parent.with_extension("")
    }

    #[test]
    fn scan_reports_no_final_status_for_a_spec_only_transcript() {
        let dir = tempfile::tempdir().expect("dir");
        let parent = dir.path().join("parent.jsonl");
        let (store, _path) = child_store(&parent, "t1");
        store
            .append_custom_entry(TASK_SPEC_CUSTOM_TYPE, &task_spec_json("t1", "", "do it"))
            .expect("append task_spec");

        let records = scan(&children_dir(&parent));
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].task_id, "t1");
        assert_eq!(records[0].final_status, None);
    }

    #[test]
    fn scan_reports_the_status_a_task_result_entry_carries() {
        let dir = tempfile::tempdir().expect("dir");
        let parent = dir.path().join("parent.jsonl");
        let (store, _path) = child_store(&parent, "t1");
        store
            .append_custom_entry(TASK_SPEC_CUSTOM_TYPE, &task_spec_json("t1", "", "do it"))
            .expect("append task_spec");
        store
            .append_custom_entry(TASK_RESULT_CUSTOM_TYPE, &task_result_json("succeeded"))
            .expect("append task_result");

        let records = scan(&children_dir(&parent));
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].final_status, Some("succeeded".to_string()));
    }

    #[test]
    fn scan_skips_a_transcript_with_no_task_spec_entry() {
        let dir = tempfile::tempdir().expect("dir");
        let parent = dir.path().join("parent.jsonl");
        let (store, _path) = child_store(&parent, "t1");
        store
            .append_message(&user("hello"))
            .expect("append message");

        let records = scan(&children_dir(&parent));
        assert!(records.is_empty(), "{records:?}");
    }

    #[test]
    fn scan_reports_started_once_the_prompt_was_sent_as_a_user_message() {
        let dir = tempfile::tempdir().expect("dir");
        let parent = dir.path().join("parent.jsonl");
        let (store, _path) = child_store(&parent, "t1");
        store
            .append_custom_entry(TASK_SPEC_CUSTOM_TYPE, &task_spec_json("t1", "", "do it"))
            .expect("append task_spec");

        assert!(!scan(&children_dir(&parent))[0].started);

        store.append_message(&user("do it")).expect("append user");
        assert!(scan(&children_dir(&parent))[0].started);
    }

    #[test]
    fn scan_marks_only_the_first_unanswered_call_as_possibly_run() {
        let dir = tempfile::tempdir().expect("dir");
        let parent = dir.path().join("parent.jsonl");
        let (store, _path) = child_store(&parent, "t1");
        store
            .append_custom_entry(TASK_SPEC_CUSTOM_TYPE, &task_spec_json("t1", "", "do it"))
            .expect("append task_spec");
        store.append_message(&user("do it")).expect("user");
        store
            .append_message(&tool_calls(&[
                ("call-1", "read"),
                ("call-2", "bash"),
                ("call-3", "write"),
            ]))
            .expect("tool calls");
        store
            .append_message(&tool_result("call-1", "read", "ok"))
            .expect("tool result");

        let records = scan(&children_dir(&parent));
        assert_eq!(records[0].unanswered.len(), 2);
        assert_eq!(records[0].unanswered[0].name, "bash");
        assert!(records[0].unanswered[0].may_have_run);
        assert_eq!(records[0].unanswered[1].name, "write");
        assert!(!records[0].unanswered[1].may_have_run);
    }

    #[test]
    fn scan_reports_the_last_assistant_message_text() {
        let dir = tempfile::tempdir().expect("dir");
        let parent = dir.path().join("parent.jsonl");
        let (store, _path) = child_store(&parent, "t1");
        store
            .append_custom_entry(TASK_SPEC_CUSTOM_TYPE, &task_spec_json("t1", "", "do it"))
            .expect("append task_spec");
        store.append_message(&user("do it")).expect("user");
        store.append_message(&assistant("first")).expect("first");
        store.append_message(&assistant("last")).expect("last");

        let records = scan(&children_dir(&parent));
        assert_eq!(records[0].last_assistant_text, "last");
    }

    #[test]
    fn mark_interrupted_appends_a_task_result_scan_then_finds() {
        let dir = tempfile::tempdir().expect("dir");
        let parent = dir.path().join("parent.jsonl");
        let (store, path) = child_store(&parent, "t1");
        store
            .append_custom_entry(TASK_SPEC_CUSTOM_TYPE, &task_spec_json("t1", "", "do it"))
            .expect("append task_spec");
        store
            .append_message(&tool_calls(&[("call-1", "read")]))
            .expect("dangling call");
        store.close().expect("close");

        mark_interrupted(&path, None).expect("mark interrupted");

        let records = scan(&children_dir(&parent));
        assert_eq!(
            records[0].final_status,
            Some(INTERRUPTED_STATUS.to_string())
        );

        // The dangling call from before mark_interrupted was repaired on disk,
        // as a side effect of Store::open: a synthetic tool result was
        // appended for it.
        let (_entries, messages) = Store::read_entries(&path).expect("read entries");
        let repaired = messages
            .iter()
            .find(|message| message.role == Role::Tool)
            .expect("a synthetic tool result was written");
        assert_eq!(repaired.blocks[0].tool_call_id, "call-1");
        assert!(repaired.blocks[0].is_error);
    }

    #[test]
    fn scan_does_not_count_other_user_text_or_an_assistant_echo_as_started() {
        let dir = tempfile::tempdir().expect("dir");
        let parent = dir.path().join("parent.jsonl");
        let (store, _path) = child_store(&parent, "t1");
        store
            .append_custom_entry(TASK_SPEC_CUSTOM_TYPE, &task_spec_json("t1", "", "do it"))
            .expect("append task_spec");
        store
            .append_message(&user("something else"))
            .expect("append user");
        store
            .append_message(&assistant("do it"))
            .expect("assistant");

        assert!(!scan(&children_dir(&parent))[0].started);
    }
}
