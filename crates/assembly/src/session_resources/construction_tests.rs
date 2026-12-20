//! Unit tests of the creation and the non-waiting stop of a session's
//! resources: the task registry's recorder context, the recovery activation
//! that only a saved session runs, and `SharedSession::stop_resources`.

use std::sync::{Arc, Mutex};

use otto_subagent::record::{
    ListQuery, ListResult, Recorder, TaskContext, TaskReader, TaskRepository, TaskRow,
};
use otto_subagent::tasks::TaskError;
use otto_subagent::{Task, TaskStatus};

use crate::builder::{Builder, SharedSession};
use crate::fixtures;

/// A task repository that keeps every recorded upsert.
#[derive(Default)]
struct RecordingRepository {
    upserts: Mutex<Vec<(TaskContext, Task)>>,
}

impl Recorder for RecordingRepository {
    fn upsert(&self, context: &TaskContext, task: &Task) {
        self.upserts
            .lock()
            .unwrap()
            .push((context.clone(), task.clone()));
    }
}

impl TaskReader for RecordingRepository {
    fn list(&self, _query: &ListQuery) -> otto_subagent::record::Result<ListResult> {
        Ok(ListResult::default())
    }

    fn get(
        &self,
        _parent_session: &str,
        _task_id: &str,
    ) -> otto_subagent::record::Result<Option<TaskRow>> {
        Ok(None)
    }
}

impl TaskRepository for RecordingRepository {}

fn probe_task() -> Task {
    Task {
        description: "probe".into(),
        ..Task::default()
    }
}

fn builder_with(root: &std::path::Path, no_session: bool) -> Builder {
    let mut builder = fixtures::builder(root, &root.join("sessions"));
    builder.shared_mut().no_session = no_session;
    builder
}

#[test]
fn the_task_registry_records_rows_under_the_session_and_workspace() {
    let root = tempfile::tempdir().unwrap();
    let mut builder = builder_with(root.path(), false);
    let repository = Arc::new(RecordingRepository::default());
    builder.shared_mut().task_recorder = Some(repository.clone());
    let session = SharedSession::memory(fixtures::header("recorded-session", root.path()));
    let mut warnings = Vec::new();

    let resources = builder.session_resources(&session, true, 65536, &mut warnings);
    let task = resources
        .tasks()
        .expect("sub-agents are enabled")
        .add(probe_task(), None, None)
        .expect("admission is open");

    let upserts = repository.upserts.lock().unwrap().clone();
    assert_eq!(upserts.len(), 1, "{upserts:?}");
    let (context, recorded) = &upserts[0];
    assert_eq!(context.parent_session, "recorded-session");
    assert_eq!(context.parent_session_path, "");
    assert_eq!(context.workspace, builder.workspace_path);
    assert_eq!(context.pid, i64::from(std::process::id()));
    assert!(!context.process_started_at.is_empty());
    assert_eq!(recorded.id, task.id);
    assert_eq!(recorded.id, "t1");
    assert_eq!(recorded.status, TaskStatus::Queued);
    assert_eq!(recorded.description, "probe");
}

#[test]
fn an_unsaved_parent_is_recorded_under_the_process_identity() {
    let root = tempfile::tempdir().unwrap();
    let mut builder = builder_with(root.path(), true);
    let repository = Arc::new(RecordingRepository::default());
    builder.shared_mut().task_recorder = Some(repository.clone());
    let session = SharedSession::memory(fixtures::header("unsaved-session", root.path()));
    let mut warnings = Vec::new();

    let resources = builder.session_resources(&session, true, 65536, &mut warnings);
    resources
        .tasks()
        .expect("sub-agents are enabled")
        .add(probe_task(), None, None)
        .expect("admission is open");

    let upserts = repository.upserts.lock().unwrap().clone();
    assert_eq!(upserts.len(), 1, "{upserts:?}");
    let context = &upserts[0].0;
    assert_eq!(
        context.parent_session,
        format!("memory:{}:{}", context.pid, context.process_started_at)
    );
    assert_eq!(context.pid, i64::from(std::process::id()));
}

/// A session without a transcript path has no saved children to recover, so
/// creation runs no recovery activation: no warning, and new admission stays
/// open.
#[test]
fn a_session_without_a_transcript_path_runs_no_recovery_activation() {
    let root = tempfile::tempdir().unwrap();
    let builder = builder_with(root.path(), false);
    let session = SharedSession::memory(fixtures::header("memory-session", root.path()));
    assert_eq!(session.path(), "");
    let mut warnings = Vec::new();

    let resources = builder.session_resources(&session, true, 65536, &mut warnings);

    assert_eq!(String::from_utf8(warnings).unwrap(), "");
    let task = resources
        .tasks()
        .expect("a session with a transcript store keeps a task registry")
        .add(probe_task(), None, None)
        .expect("admission is open");
    assert_eq!(task.id, "t1");
}

#[test]
fn stopping_the_resources_closes_the_task_registry_without_waiting() {
    let root = tempfile::tempdir().unwrap();
    let builder = builder_with(root.path(), false);
    let session = SharedSession::memory(fixtures::header("stopped-session", root.path()));
    let mut warnings = Vec::new();
    let resources = builder.session_resources(&session, true, 65536, &mut warnings);
    assert!(!resources.is_closed());

    session.stop_resources();

    assert!(resources.is_closed());
    assert_eq!(
        resources
            .tasks()
            .expect("task registry")
            .add(probe_task(), None, None),
        Err(TaskError::Closed)
    );
    // Idempotent.
    session.stop_resources();
    assert!(resources.is_closed());
}

#[test]
fn stopping_a_session_without_resources_does_nothing() {
    let session = SharedSession::memory(otto_transcript::Header::default());
    session.stop_resources();
    assert!(session.resources().is_none());
}
