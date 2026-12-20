//! `Controller::observer_snapshot` over a fake task repository: the store
//! query, the filtering and capping of stored rows, the terminal transcript
//! cache, and the session check after the reads.

use super::*;
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc;
use std::time::Duration;

use otto_subagent::record::{ListResult, Recorder, TaskContext, TaskReader, TaskRepository};

/// A task repository that records every list query and answers it with
/// `page`. When `gate` is set, the first list call reports that it started
/// and waits for the release before it answers.
#[derive(Default)]
struct FakeRepository {
    page: Mutex<ListResult>,
    queries: Mutex<Vec<ListQuery>>,
    gate: Mutex<Option<(tokio::sync::oneshot::Sender<()>, mpsc::Receiver<()>)>>,
}

impl FakeRepository {
    fn answer(&self, tasks: Vec<TaskRow>, next_before: &str) {
        *self.page.lock().unwrap() = ListResult {
            tasks,
            next_before: next_before.into(),
        };
    }
}

impl Recorder for FakeRepository {
    fn upsert(&self, _: &TaskContext, _: &otto_subagent::tasks::Task) {}
}

impl TaskReader for FakeRepository {
    fn list(&self, query: &ListQuery) -> otto_subagent::record::Result<ListResult> {
        self.queries.lock().unwrap().push(query.clone());
        let gate = self.gate.lock().unwrap().take();
        if let Some((started, release)) = gate {
            started.send(()).expect("test waits for the list call");
            release
                .recv_timeout(Duration::from_secs(30))
                .expect("release the list call");
        }
        Ok(self.page.lock().unwrap().clone())
    }

    fn get(&self, _: &str, _: &str) -> otto_subagent::record::Result<Option<TaskRow>> {
        Ok(None)
    }
}

impl TaskRepository for FakeRepository {}

struct Observed {
    controller: Arc<Controller>,
    parent: String,
    parent_path: String,
    workspace: String,
    session_root: PathBuf,
}

impl Observed {
    /// A stored row of this parent session, parent path and workspace.
    fn row(&self, task_id: &str, status: &str, created_at: &str) -> TaskRow {
        TaskRow {
            parent_session: self.parent.clone(),
            task_id: task_id.into(),
            workspace: self.workspace.clone(),
            parent_session_path: self.parent_path.clone(),
            status: status.into(),
            created_at: created_at.into(),
            ..Default::default()
        }
    }
}

/// A controller whose task store is `repository` and whose parent session has
/// a transcript file.
async fn observed(
    workspace: &std::path::Path,
    sessions: &std::path::Path,
    repository: Arc<FakeRepository>,
    dynamic_content: bool,
) -> Observed {
    let mut builder = otto_assembly::fixtures::builder(workspace, sessions);
    builder.shared_mut().task_recorder = Some(repository);
    let session_root = builder.session_root.clone();
    let runtime = otto_assembly::fixtures::initial_runtime(&builder);
    let session = builder.create_session(&runtime).unwrap();
    let runner = builder.build_runner(&session, &runtime).await.unwrap();
    session
        .append(Message {
            role: Role::User,
            created_at: chrono::DateTime::from_timestamp(1_793_750_000, 0).unwrap(),
            blocks: vec![Block::text("parent prompt")],
            ..Default::default()
        })
        .await
        .unwrap();
    let info = builder.runtime_info(&runtime);
    let controller = Arc::new(Controller::new(
        builder,
        dynamic_content,
        session,
        runner,
        info,
    ));
    let (parent, parent_path, workspace) = {
        let state = controller.lock();
        let current = state.current.as_ref().unwrap();
        (
            current.session.header().id,
            current.path(),
            current.workspace.clone(),
        )
    };
    assert!(!parent_path.is_empty());
    Observed {
        controller,
        parent,
        parent_path,
        workspace,
        session_root,
    }
}

fn ids(snapshot: &ObserverSnapshot) -> Vec<String> {
    snapshot
        .tasks
        .iter()
        .map(|task| task.row.task_id.clone())
        .collect()
}

#[tokio::test]
async fn observer_is_unavailable_without_dynamic_content() {
    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let repository = Arc::new(FakeRepository::default());
    let observed = observed(workspace.path(), sessions.path(), repository.clone(), false).await;

    assert_eq!(
        observed.controller.observer_snapshot().err().as_deref(),
        Some("session observer unavailable")
    );
    assert!(repository.queries.lock().unwrap().is_empty());
}

/// The store is asked for this parent session and workspace, with one row
/// more than the snapshot holds so that a longer history is detected.
#[tokio::test]
async fn observer_queries_this_parent_and_workspace_for_one_row_over_the_cap() {
    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let repository = Arc::new(FakeRepository::default());
    let observed = observed(workspace.path(), sessions.path(), repository.clone(), true).await;

    let snapshot = observed.controller.observer_snapshot().unwrap();
    assert!(snapshot.tasks.is_empty());
    assert!(!snapshot.truncated);
    let queries = repository.queries.lock().unwrap().clone();
    assert_eq!(queries.len(), 1);
    assert_eq!(
        queries[0].parent_session.as_deref(),
        Some(observed.parent.as_str())
    );
    assert_eq!(
        queries[0].workspace.as_deref(),
        Some(observed.workspace.as_str())
    );
    assert_eq!(queries[0].limit, Some(MAX_TASKS as u32 + 1));
    assert_eq!(queries[0].status, None);
    assert_eq!(queries[0].before, None);
}

#[tokio::test]
async fn observer_is_truncated_when_the_store_reports_older_rows() {
    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let repository = Arc::new(FakeRepository::default());
    let observed = observed(workspace.path(), sessions.path(), repository.clone(), true).await;
    repository.answer(Vec::new(), "2026-01-01T00:00:00Z");

    let snapshot = observed.controller.observer_snapshot().unwrap();
    assert!(snapshot.tasks.is_empty());
    assert!(snapshot.truncated);
}

/// A stored row is shown only when its parent session, parent session path
/// and workspace all match the current session.
#[tokio::test]
async fn observer_drops_stored_rows_of_another_parent_path_or_workspace() {
    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let repository = Arc::new(FakeRepository::default());
    let observed = observed(workspace.path(), sessions.path(), repository.clone(), true).await;
    let created = "2026-01-01T00:00:00Z";
    repository.answer(
        vec![
            observed.row("t1", "succeeded", created),
            TaskRow {
                parent_session_path: "<sessions>/other.jsonl".into(),
                ..observed.row("t2", "succeeded", created)
            },
            TaskRow {
                workspace: "<other-workspace>".into(),
                ..observed.row("t3", "succeeded", created)
            },
            TaskRow {
                parent_session: "other-parent".into(),
                ..observed.row("t4", "succeeded", created)
            },
        ],
        "",
    );

    let snapshot = observed.controller.observer_snapshot().unwrap();
    assert_eq!(ids(&snapshot), ["t1"]);
    assert!(!snapshot.truncated);
}

/// At most `MAX_TASKS` rows are shown, newest first; exactly `MAX_TASKS` is
/// not truncated, one more drops the oldest and is truncated.
#[tokio::test]
async fn observer_keeps_the_newest_max_tasks_rows() {
    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let repository = Arc::new(FakeRepository::default());
    let observed = observed(workspace.path(), sessions.path(), repository.clone(), true).await;
    let rows = |count: usize| -> Vec<TaskRow> {
        (0..count)
            .map(|index| {
                observed.row(
                    &format!("t{index:02}"),
                    "succeeded",
                    &format!("2026-01-01T00:00:{index:02}Z"),
                )
            })
            .collect()
    };

    repository.answer(rows(MAX_TASKS), "");
    let snapshot = observed.controller.observer_snapshot().unwrap();
    assert_eq!(snapshot.tasks.len(), MAX_TASKS);
    assert!(!snapshot.truncated);

    repository.answer(rows(MAX_TASKS + 1), "");
    let snapshot = observed.controller.observer_snapshot().unwrap();
    let shown = ids(&snapshot);
    assert_eq!(shown.len(), MAX_TASKS);
    assert_eq!(shown.first().map(String::as_str), Some("t32"));
    assert_eq!(shown.last().map(String::as_str), Some("t01"));
    assert!(snapshot.truncated);
}

/// The terminal transcript cache keeps only entries of the current parent
/// session and of tasks in the snapshot. A finished task's entry is reused
/// and kept; an active task's history is read again and not cached.
#[tokio::test]
async fn observer_cache_keeps_finished_tasks_of_this_session_only() {
    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let repository = Arc::new(FakeRepository::default());
    let observed = observed(workspace.path(), sessions.path(), repository.clone(), true).await;
    let parent_path = std::path::Path::new(&observed.parent_path);
    let finished_path = child_transcript_of(parent_path, "retained answer").await;
    let running_path = parent_path.with_extension("").join("t2-copy.jsonl");
    std::fs::copy(&finished_path, &running_path).unwrap();
    let finished = TaskRow {
        session_path: finished_path,
        ..observed.row("t1", "succeeded", "2026-01-01T00:00:01Z")
    };
    let running = TaskRow {
        session_path: running_path.to_string_lossy().into_owned(),
        ..observed.row("t2", "running", "2026-01-01T00:00:02Z")
    };
    repository.answer(vec![finished.clone(), running], "");

    let mut sentinel = history::read(&observed.session_root, &finished, None).expect("history");
    sentinel.entries[0].text = "cache hit sentinel".into();
    {
        let mut cache = observed.controller.observer_cache.0.lock().unwrap();
        cache.insert((observed.parent.clone(), "t1".into()), sentinel.clone());
        cache.insert((observed.parent.clone(), "gone".into()), sentinel.clone());
        cache.insert(("other-session".into(), "t1".into()), sentinel);
    }

    let snapshot = observed.controller.observer_snapshot().unwrap();
    assert_eq!(ids(&snapshot), ["t2", "t1"]);
    assert_eq!(snapshot.tasks[0].entries[0].text, "retained answer");
    assert_eq!(snapshot.tasks[1].entries[0].text, "cache hit sentinel");
    let keys: BTreeSet<(String, String)> = observed
        .controller
        .observer_cache
        .0
        .lock()
        .unwrap()
        .keys()
        .cloned()
        .collect();
    assert_eq!(
        keys,
        BTreeSet::from([(observed.parent.clone(), "t1".to_string())])
    );
}

/// A session switch while the store is read makes the snapshot fail
/// instead of returning rows of the previous session.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn observer_fails_when_the_session_changes_during_the_read() {
    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let repository = Arc::new(FakeRepository::default());
    let observed = observed(workspace.path(), sessions.path(), repository.clone(), true).await;
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = mpsc::channel();
    *repository.gate.lock().unwrap() = Some((started_tx, release_rx));

    let controller = Arc::clone(&observed.controller);
    let snapshot = tokio::task::spawn_blocking(move || controller.observer_snapshot());
    tokio::time::timeout(Duration::from_secs(30), started_rx)
        .await
        .expect("the snapshot reads the store")
        .unwrap();
    observed
        .controller
        .new_session()
        .await
        .expect("switch session");
    release_tx.send(()).unwrap();

    let result = tokio::time::timeout(Duration::from_secs(30), snapshot)
        .await
        .expect("the snapshot finishes")
        .unwrap();
    assert_eq!(
        result.err().as_deref(),
        Some("session changed while reading observer")
    );
}
