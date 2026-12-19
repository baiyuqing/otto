//! The default bodies of `SessionHandle` and `SessionRepository`: what a
//! repository that does not override an operation returns. Unsupported
//! operations fail closed, as the trait documentation states.

use super::*;
use crate::recall::Query;
use crate::{
    Forked, PosixSessionRepository, PreparedSession, SessionHandle, SessionRepository, lease,
};
use async_trait::async_trait;
use otto_core::session_error::SessionError;
use otto_redact::redactor::Redactor;
use otto_transcript::{
    AppendOutcome, Capabilities, CompactionMetadata, ForkError, ForkPoint, Header, InterruptedTurn,
    ListResult, PiError, PlanStep, RuntimeMetadata, Session, SessionInfo, TurnMemoryReferences,
    operation::OperationFact,
};

/// A handle that overrides only the required `SessionHandle` methods and
/// forwards `Session` to a real store.
struct DefaultHandle(Store);

#[async_trait]
impl Session for DefaultHandle {
    fn messages(&self) -> Vec<otto_core::model::Message> {
        Session::messages(&self.0)
    }
    async fn append(&self, message: otto_core::model::Message) -> Result<(), SessionError> {
        Session::append(&self.0, message).await
    }
    fn latest_compaction(&self) -> Option<CompactionMetadata> {
        Session::latest_compaction(&self.0)
    }
    async fn append_compaction(
        &self,
        checkpoint: CompactionCheckpoint,
    ) -> Result<CompactionMetadata, SessionError> {
        Session::append_compaction(&self.0, checkpoint).await
    }
    async fn append_operation_fact(&self, fact: OperationFact) -> Result<(), SessionError> {
        Session::append_operation_fact(&self.0, fact).await
    }
    async fn append_custom(&self, custom_type: &str, data: &str) -> Result<(), SessionError> {
        Session::append_custom(&self.0, custom_type, data).await
    }
    fn observed_capabilities(&self) -> Option<Capabilities> {
        Session::observed_capabilities(&self.0)
    }
    fn interrupted_turn(&self) -> Option<InterruptedTurn> {
        Session::interrupted_turn(&self.0)
    }
    fn plan(&self) -> Vec<PlanStep> {
        Session::plan(&self.0)
    }
    fn memory_references(&self) -> Vec<TurnMemoryReferences> {
        Session::memory_references(&self.0)
    }
    async fn append_input_if_absent(
        &self,
        input_id: &str,
        message: otto_core::model::Message,
    ) -> Result<AppendOutcome, SessionError> {
        Session::append_input_if_absent(&self.0, input_id, message).await
    }
    fn has_input(&self, input_id: &str) -> bool {
        Session::has_input(&self.0, input_id)
    }
}

impl SessionHandle for DefaultHandle {
    fn header(&self) -> Header {
        self.0.header()
    }
    fn name(&self) -> String {
        self.0.name()
    }
    fn path(&self) -> String {
        self.0.path()
    }
    fn rename(&self, name: &str) -> Result<(), String> {
        self.0.rename(name).map_err(|error| error.to_string())
    }
    fn update_thinking_level(&self, thinking: &str) -> Result<(), String> {
        self.0
            .update_thinking_level(thinking)
            .map_err(|error| error.to_string())
    }
    fn update_runtime(&self, runtime: &RuntimeMetadata) -> Result<(), String> {
        self.0
            .update_runtime(runtime)
            .map_err(|error| error.to_string())
    }
    fn close(&self) -> Result<(), String> {
        self.0.close().map_err(|error| error.to_string())
    }
}

#[test]
fn default_handle_operations_without_a_journal_fail_closed() {
    let temp = TempDir::new();
    let (store, root) = new_store(&temp);
    store.append_message(&user("default handle")).unwrap();
    store.append_custom_entry("test.a", r#"{"v":1}"#).unwrap();
    let path = store.path();
    let workspace = store.header().workspace;
    let handle = DefaultHandle(store);

    assert_eq!(
        handle.append_input_submissions("{}").unwrap_err(),
        "input recovery recording is unavailable for this session repository"
    );
    assert_eq!(
        handle.input_submission_events().unwrap_err(),
        "input recovery reading is unavailable for this session repository"
    );
    assert_eq!(
        handle.append_local_command("{}").unwrap_err(),
        "local command recording is unavailable for this session repository"
    );
    assert!(!handle.supports_recall());
    let recalled = handle.recall(Query::Search("default"), &Redactor::new(&[]));
    assert!(recalled.limited);
    assert!(recalled.items.is_empty());
    assert_eq!(handle.custom_data("test.a"), None);
    assert_eq!(
        handle.permanent_delete(&root, &workspace).unwrap_err(),
        "permanent session deletion is unavailable"
    );
    assert!(Path::new(&path).exists());
    handle.close().unwrap();
}

#[test]
fn the_default_record_thinking_level_updates_the_thinking_level() {
    let temp = TempDir::new();
    let (store, _) = new_store(&temp);
    let handle = DefaultHandle(store);
    handle.record_thinking_level("high").unwrap();
    assert_eq!(handle.0.recorded_thinking_level().as_deref(), Some("high"));
    assert!(handle.record_thinking_level("bogus").is_err());
}

/// The two listed sessions both test repositories return from `list`.
fn listed_sessions() -> Vec<SessionInfo> {
    let session = |id: &str, path: &str| SessionInfo {
        id: id.into(),
        path: path.into(),
        ..SessionInfo::default()
    };
    vec![
        session("first", "/sessions/first.jsonl"),
        session("second", "/sessions/second.jsonl"),
    ]
}

/// Implements `SessionRepository` for `$name` with only the required
/// methods, plus the extra methods given: `list` returns
/// `listed_sessions()` and the others are not called by these tests.
macro_rules! listing_repository {
    ($name:ident { $($extra:item)* }) => {
        impl SessionRepository for $name {
            $($extra)*
            fn create_lazy(
                &self,
                _root: &Path,
                _header: Header,
                _failover_seconds: Option<u64>,
            ) -> Result<Arc<dyn SessionHandle>, String> {
                unimplemented!("not used by these tests")
            }
            fn create_child_lazy(
                &self,
                _parent_reference: &str,
                _name: &str,
                _header: Header,
                _parent_writer: Option<Arc<dyn crate::WriterOwnership>>,
            ) -> Result<(Arc<dyn SessionHandle>, String), String> {
                unimplemented!("not used by these tests")
            }
            fn prepare(
                &self,
                _reference: &str,
                _create_lease: Option<u64>,
            ) -> Result<Box<dyn PreparedSession>, String> {
                unimplemented!("not used by these tests")
            }
            fn prepare_listed(
                &self,
                _root: &Path,
                _workspace: &str,
                _reference: &str,
                _create_lease: Option<u64>,
            ) -> Result<Box<dyn PreparedSession>, PiError> {
                unimplemented!("not used by these tests")
            }
            fn list(
                &self,
                _root: &Path,
                _workspace: &str,
                _current_reference: &str,
                _limit: usize,
            ) -> Result<ListResult, String> {
                Ok(ListResult {
                    sessions: listed_sessions(),
                    ..ListResult::default()
                })
            }
            fn archive(
                &self,
                _root: &Path,
                _workspace: &str,
                _reference: &str,
            ) -> Result<crate::ArchiveResult, PiError> {
                unimplemented!("not used by these tests")
            }
            fn fork(
                &self,
                _reference: &str,
                _before: Option<&str>,
                _new_id: &str,
                _request_id: Option<&str>,
            ) -> Result<Forked, ForkError> {
                unimplemented!("not used by these tests")
            }
            fn fork_points(&self, _reference: &str) -> Result<Vec<ForkPoint>, String> {
                unimplemented!("not used by these tests")
            }
            fn fork_context(
                &self,
                _reference: &str,
                _prompt: &str,
            ) -> Result<Vec<otto_core::model::Message>, String> {
                unimplemented!("not used by these tests")
            }
        }
    };
}

/// Overrides no default method of `SessionRepository`.
struct BareRepository;
listing_repository!(BareRepository {});

/// Overrides `custom_data` to answer `<reference>|<custom_type>`, so a test
/// can see which listed reference the default `custom_data_for` read.
struct EchoingRepository;
listing_repository!(EchoingRepository {
    fn custom_data(&self, reference: &str, custom_type: &str) -> Option<String> {
        Some(format!("{reference}|{custom_type}"))
    }
});

#[test]
fn default_repository_operations_without_support_fail_closed() {
    let repository = BareRepository;
    let root = Path::new("/sessions-root");
    assert_eq!(
        repository.custom_data("/sessions/first.jsonl", "test.a"),
        None
    );
    assert_eq!(
        repository.list_for_delete(root, "/workspace").unwrap_err(),
        "complete session enumeration for deletion is unavailable"
    );
    assert_eq!(
        repository
            .permanent_delete(root, "/workspace", "/sessions/first.jsonl")
            .unwrap_err()
            .to_string(),
        "permanent session deletion is unavailable"
    );
    assert_eq!(repository.lease_wait("/sessions/first.jsonl"), None);
}

#[test]
fn the_default_custom_data_for_reads_the_listed_session_with_that_id() {
    let repository = EchoingRepository;
    let root = Path::new("/sessions-root");
    assert_eq!(
        repository
            .custom_data_for(root, "/workspace", "second", "test.a")
            .as_deref(),
        Some("/sessions/second.jsonl|test.a")
    );
    assert_eq!(
        repository
            .custom_data_for(root, "/workspace", "first", "test.b")
            .as_deref(),
        Some("/sessions/first.jsonl|test.b")
    );
    assert_eq!(
        repository.custom_data_for(root, "/workspace", "absent", "test.a"),
        None
    );
}

fn posix_repository() -> PosixSessionRepository {
    PosixSessionRepository::new(
        Arc::new(PosixDriver),
        lease::Keeper::new(Box::new(|| {}), std::time::Duration::from_secs(1)),
    )
}

#[test]
fn the_default_read_transcript_returns_the_entries_and_messages_of_the_file() {
    let temp = TempDir::new();
    let (store, _) = new_store(&temp);
    store.append_message(&user("read one")).unwrap();
    store.append_message(&assistant("read two")).unwrap();
    let path = store.path();
    let (entries, messages) = posix_repository()
        .read_transcript(Path::new(&path))
        .unwrap();
    assert_eq!(messages, store.messages());
    assert_eq!(messages.len(), 2);
    let ids: Vec<_> = entries.iter().map(|entry| entry.id.clone()).collect();
    let expected: Vec<_> = json_lines(Path::new(&path))
        .iter()
        .skip(1)
        .map(|line| line["id"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(ids, expected);
}

#[test]
fn the_default_transcript_format_is_plaintext_jsonl() {
    let repository = posix_repository();
    assert_eq!(repository.transcript_suffix(), ".jsonl");
    let bytes = b"{\"type\":\"session\"}\n";
    assert_eq!(
        repository
            .transcript_jsonl(Path::new("/sessions/a.jsonl"), bytes)
            .unwrap()
            .as_ref(),
        bytes
    );
    assert_eq!(
        repository
            .transcript_jsonl(Path::new("/sessions/a.jsonl.ottoenc"), bytes)
            .unwrap_err(),
        "not a plaintext transcript"
    );
}
