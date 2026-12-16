//! Native session operations exposed to runtime consumers.

use std::path::Path;
use std::sync::Arc;

use otto_core::model::Message;
use otto_transcript::{
    ForkError, ForkPoint, ForkRecord, Header, ListResult, PiError, RuntimeMetadata, Session,
    SessionInfo, Snapshot, Warning,
};

use super::lease::LeaseWait;
use super::{ArchiveResult, Forked, Recovery};

/// The current session writer authority, independent of its storage protocol.
pub trait WriterOwnership: std::fmt::Debug + Send + Sync {
    fn check(&self) -> Result<(), String>;
    fn release(&self) -> Result<(), String>;
}

/// Native session operations used by frontends and runtime composition.
pub trait SessionHandle: Session + Send + Sync {
    /// Persist an already-sanitized local submission event before clearing the editor.
    fn append_input_submissions(&self, _encoded: &str) -> Result<(), String> {
        Err("input recovery recording is unavailable for this session repository".into())
    }
    /// Append-order local submission events; unsupported repositories fail closed.
    fn input_submission_events(&self) -> Result<Vec<String>, String> {
        Err("input recovery reading is unavailable for this session repository".into())
    }
    /// Record an already-scanned independent Pi custom event, synchronously.
    fn append_local_command(&self, _encoded: &str) -> Result<(), String> {
        Err("local command recording is unavailable for this session repository".into())
    }
    /// Human-only command observations; never part of `Session::messages`.
    fn local_commands(&self) -> Vec<otto_transcript::local_command::LocalCommandReceipt> {
        Vec::new()
    }
    fn header(&self) -> Header;
    fn name(&self) -> String;
    fn path(&self) -> String;
    fn rename(&self, name: &str) -> Result<(), String>;
    fn update_thinking_level(&self, thinking: &str) -> Result<(), String>;
    /// Records the effort the session runs with, even when it equals the
    /// unrecorded default, without creating a lazy session's file.
    fn record_thinking_level(&self, thinking: &str) -> Result<(), String> {
        self.update_thinking_level(thinking)
    }
    fn update_runtime(&self, runtime: &RuntimeMetadata) -> Result<(), String>;
    fn close(&self) -> Result<(), String>;

    /// Local-only projection; implementations without a durable journal fail closed.
    fn supports_recall(&self) -> bool {
        false
    }
    fn recall(
        &self,
        _query: crate::recall::Query<'_>,
        _redactor: &dyn otto_core::redaction::RecallRedaction,
    ) -> crate::recall::RecallResult {
        crate::recall::RecallResult {
            limited: true,
            ..Default::default()
        }
    }

    /// Latest native custom record on the complete active path, including
    /// records before compaction. Unsupported repositories return no evidence.
    fn custom_data(&self, _custom_type: &str) -> Option<String> {
        None
    }

    /// Irreversibly removes this exclusively owned session and its sidecars.
    /// Unsupported repositories fail closed.
    fn permanent_delete(&self, _root: &Path, _workspace: &str) -> Result<(), String> {
        Err("permanent session deletion is unavailable".into())
    }

    fn archive(&self, _root: &Path, _workspace: &str) -> Result<ArchiveResult, String> {
        Err("session persistence is disabled".to_string())
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot::default()
    }

    fn lease(&self) -> Option<Arc<dyn WriterOwnership>> {
        None
    }

    fn take_recovery(&self) -> Option<Recovery> {
        None
    }

    /// Where this session was forked from, when it is a fork.
    fn forked_from(&self) -> Option<ForkRecord> {
        None
    }

    /// Appends a plain custom entry once the session is persisted. A handle
    /// whose backing file does not exist yet queues the entry and writes it
    /// right after the header and runtime entry when the first durable write
    /// creates the file; a handle with a file writes it immediately. The
    /// default implementation writes immediately through
    /// [`Session::append_custom`]. The returned future is boxed so the trait
    /// stays usable as `dyn SessionHandle`.
    fn append_custom_when_created<'a>(
        &'a self,
        custom_type: &'a str,
        data: &'a str,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<Output = Result<(), otto_core::session_error::SessionError>>
                + Send
                + 'a,
        >,
    > {
        Box::pin(self.append_custom(custom_type, data))
    }
}

/// A prepared native session held until identity is revalidated and activated.
pub trait PreparedSession: Send + Sync {
    fn info(&self) -> SessionInfo;
    fn with_replayable(self: Box<Self>, replayable: fn(&str) -> bool) -> Box<dyn PreparedSession>;
    fn activate(self: Box<Self>) -> Result<(Arc<dyn SessionHandle>, Vec<Warning>), String>;
    fn close(self: Box<Self>) -> Result<(), String>;
}

/// A concrete session location for deletion target resolution.
///
/// Duplicate IDs and names are deliberately retained. Callers must resolve an
/// ID before a name and reject ambiguous matches across the complete result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeleteCandidate {
    pub id: String,
    pub name: String,
    pub path: String,
    pub archived: bool,
}

/// Discovery, creation and preparation boundary for native session repositories.
/// References are opaque to callers; POSIX accepts the legacy path reference.
pub trait SessionRepository: Send + Sync {
    /// Read-only native custom evidence lookup; unsupported repositories fail closed.
    fn custom_data(&self, _reference: &str, _custom_type: &str) -> Option<String> {
        None
    }
    fn custom_data_for(
        &self,
        root: &Path,
        workspace: &str,
        session_id: &str,
        custom_type: &str,
    ) -> Option<String> {
        let source = self
            .list(root, workspace, "", super::MAX_LIST_SESSIONS)
            .ok()?
            .sessions
            .into_iter()
            .find(|session| session.id == session_id)?;
        self.custom_data(&source.path, custom_type)
    }
    fn create_lazy(
        &self,
        root: &Path,
        header: Header,
        failover_seconds: Option<u64>,
    ) -> Result<Arc<dyn SessionHandle>, String>;
    fn create_child_lazy(
        &self,
        parent_reference: &str,
        name: &str,
        header: Header,
        parent_writer: Option<Arc<dyn WriterOwnership>>,
    ) -> Result<(Arc<dyn SessionHandle>, String), String>;
    /// The wait a `prepare` or `prepare_listed` of `reference` would start
    /// now before taking over a lease whose holder stopped without releasing
    /// it, or `None` when it would not wait. Read-only. The state can change
    /// before the open, so the result is advisory: it can make a notice
    /// inaccurate, never the open. Repositories without leases return `None`.
    fn lease_wait(&self, _reference: &str) -> Option<LeaseWait> {
        None
    }
    fn prepare(
        &self,
        reference: &str,
        create_lease: Option<u64>,
    ) -> Result<Box<dyn PreparedSession>, String>;
    fn prepare_listed(
        &self,
        root: &Path,
        workspace: &str,
        reference: &str,
        create_lease: Option<u64>,
    ) -> Result<Box<dyn PreparedSession>, PiError>;
    fn list(
        &self,
        root: &Path,
        workspace: &str,
        current_reference: &str,
        limit: usize,
    ) -> Result<ListResult, String>;
    /// Enumerates all active and archived sessions owned by this workspace.
    /// No display limit, truncation or ID deduplication is applied. Any unreadable,
    /// invalid or changed candidate fails the entire read; never delete from a
    /// partial result. Deletion must still revalidate the selected path.
    fn list_for_delete(
        &self,
        _root: &Path,
        _workspace: &str,
    ) -> Result<Vec<DeleteCandidate>, String> {
        Err("complete session enumeration for deletion is unavailable".into())
    }
    fn archive(
        &self,
        root: &Path,
        workspace: &str,
        reference: &str,
    ) -> Result<ArchiveResult, PiError>;
    /// Irreversibly removes a listed session, refusing any active writer.
    fn permanent_delete(
        &self,
        _root: &Path,
        _workspace: &str,
        _reference: &str,
    ) -> Result<(), PiError> {
        Err(PiError::other("permanent session deletion is unavailable"))
    }
    /// Writes a new session `new_id` beside `reference` whose history is
    /// `reference`'s up to the turn the user message `before` opens, or up to
    /// the last turn boundary without `before`. `reference` is only read.
    fn fork(
        &self,
        reference: &str,
        before: Option<&str>,
        new_id: &str,
        request_id: Option<&str>,
    ) -> Result<Forked, ForkError>;
    /// The places `reference` can be forked, oldest first.
    fn fork_points(&self, reference: &str) -> Result<Vec<ForkPoint>, String>;
    /// The entries and messages of the transcript file `path`, read without
    /// a lock, in the format this repository writes. An incomplete last
    /// record is left out. Trace, sub-agent recovery and task readers use it.
    fn read_transcript(
        &self,
        path: &Path,
    ) -> Result<(Vec<otto_transcript::PiEntry>, Vec<Message>), String> {
        crate::Store::read_entries(path).map_err(|error| error.to_string())
    }
    /// The file-name suffix of the transcripts this repository writes:
    /// `.jsonl`, or `.jsonl.ottoenc` for passphrase-encrypted transcripts.
    /// Sub-agent transcripts use the same suffix as their parent.
    fn transcript_suffix(&self) -> &'static str {
        crate::PLAINTEXT_TRANSCRIPT_SUFFIX
    }
    /// The Pi JSONL of the transcript file `path` from `bytes`, its contents
    /// as the caller read them without a lock. A plaintext repository returns
    /// the bytes of a `.jsonl` file unchanged; a passphrase repository
    /// authenticates and decrypts a `.jsonl.ottoenc` file, leaving out a frame
    /// still being appended at the end. Sub-agent recovery and task-history
    /// readers use this so that they read the format this repository writes.
    fn transcript_jsonl<'a>(
        &self,
        path: &Path,
        bytes: &'a [u8],
    ) -> Result<std::borrow::Cow<'a, [u8]>, String> {
        if !path
            .to_string_lossy()
            .ends_with(crate::PLAINTEXT_TRANSCRIPT_SUFFIX)
        {
            return Err("not a plaintext transcript".into());
        }
        Ok(std::borrow::Cow::Borrowed(bytes))
    }
    /// Opens the sub-agent transcript `path` for appending after recovery
    /// read it as `bytes` from the file with the device and inode `identity`.
    /// Under the writer lock, before any repair, the file must still have that
    /// identity and those contents. Its dangling tool calls are then repaired,
    /// none left for replay. Recovery opens a plaintext `.jsonl` child itself,
    /// so only the passphrase repository implements this.
    fn open_recovered_child(
        &self,
        _path: &Path,
        _identity: (u64, u64),
        _bytes: &[u8],
    ) -> Result<crate::Store, String> {
        Err("this repository does not open sub-agent transcripts for recovery".into())
    }
    /// The messages `reference` held before the turn that the user prompt
    /// named by `prompt` opens (see `fork_point_by_prompt`). `reference` is
    /// only read.
    fn fork_context(&self, reference: &str, prompt: &str) -> Result<Vec<Message>, String>;
}
