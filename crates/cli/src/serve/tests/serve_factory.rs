//! `ServeFactory` listing, sandbox reload, query and removal tests.

use super::*;

/// Loads `path` with an offline (`driver = "off"`) sandbox, so its host has
/// a sandbox reloader and a command executor.
async fn offline_host(home: &Path, path: &Path) -> Arc<WorkspaceHost> {
    let shared = otto_assembly::fixtures::shared_with_offline_sandbox(home);
    std::fs::write(&shared.config_path, "[sandbox]\ndriver='off'\n").expect("config");
    let registry = Workspaces {
        startup: shared.home.clone(),
        startup_host: dummy_host(home, home),
        roots: Vec::new(),
        config_path: PathBuf::new(),
        loaded: Default::default(),
    };
    let (host, _) = registry
        .load(
            path,
            &shared,
            &CancellationToken::new(),
            &mut Vec::new(),
            false,
        )
        .await
        .expect("load workspace");
    host
}

/// A factory whose startup workspace is the first of `hosts`.
fn factory_of(hosts: &[(&Path, &Arc<WorkspaceHost>)]) -> ServeFactory {
    let (startup, startup_host) = hosts[0];
    ServeFactory {
        workspaces: Arc::new(Workspaces {
            startup: startup.to_string_lossy().into_owned(),
            startup_host: Arc::clone(startup_host),
            roots: Vec::new(),
            config_path: PathBuf::new(),
            loaded: tokio::sync::Mutex::new(
                hosts
                    .iter()
                    .map(|(path, host)| (path.to_string_lossy().into_owned(), Arc::clone(host)))
                    .collect(),
            ),
        }),
        delivery: None,
        runtime: otto_assembly::fixtures::initial_runtime(&startup_host.builder),
        cancel: CancellationToken::new(),
    }
}

async fn close_sandbox(host: &WorkspaceHost) {
    let reloader = host.reloader.as_ref().expect("reloader");
    reloader.control.close().await.expect("close sandbox");
}

/// Writes one readable session and one unreadable `.jsonl` file for `host`,
/// and returns the readable session's id.
async fn seed_sessions(host: &WorkspaceHost) -> String {
    let runtime = otto_assembly::fixtures::initial_runtime(&host.builder);
    let session = host.builder.create_session(&runtime).expect("session");
    session
        .append(otto_assembly::fixtures::user("hello"))
        .await
        .expect("persist the first message");
    let path = PathBuf::from(session.path());
    std::fs::write(
        path.with_file_name(format!("{}.jsonl", "0".repeat(32))),
        "not a session\n",
    )
    .expect("unreadable session");
    path.file_stem()
        .expect("file stem")
        .to_string_lossy()
        .into_owned()
}

#[tokio::test]
async fn listing_merges_the_sessions_and_skip_counts_of_every_workspace() {
    let first = tempfile::tempdir().expect("first");
    let first_path = canonical_directory(first.path()).expect("canonical");
    let second = tempfile::tempdir().expect("second");
    let second_path = canonical_directory(second.path()).expect("canonical");
    let sessions = tempfile::tempdir().expect("sessions");
    let first_host = dummy_host(&first_path, sessions.path());
    let second_host = dummy_host(&second_path, sessions.path());
    let first_id = seed_sessions(&first_host).await;
    let second_id = seed_sessions(&second_host).await;
    let factory = factory_of(&[(&first_path, &first_host), (&second_path, &second_host)]);

    let all = factory.list(None).await.expect("loaded").expect("list");
    let mut ids: Vec<_> = all.sessions.iter().map(|entry| entry.id.clone()).collect();
    ids.sort();
    let mut expected = vec![first_id, second_id.clone()];
    expected.sort();
    assert_eq!(ids, expected);
    assert_eq!(all.skipped, 2);

    let one = factory
        .list(Some(&second_path.to_string_lossy()))
        .await
        .expect("loaded")
        .expect("list");
    assert_eq!(one.sessions.len(), 1);
    assert_eq!(one.sessions[0].id, second_id);
    assert_eq!(one.skipped, 1);

    assert!(factory.list(Some("/not/loaded")).await.is_none());
}

#[tokio::test]
async fn sandbox_reload_covers_startup_and_the_other_workspaces_separately() {
    let home = tempfile::tempdir().expect("home");
    let first = tempfile::tempdir().expect("first");
    let first_path = canonical_directory(first.path()).expect("canonical");
    let second = tempfile::tempdir().expect("second");
    let second_path = canonical_directory(second.path()).expect("canonical");
    let first_host = offline_host(home.path(), &first_path).await;
    let second_host = offline_host(home.path(), &second_path).await;
    let factory = factory_of(&[(&first_path, &first_host), (&second_path, &second_host)]);

    assert!(factory.sandbox_reload_available());
    let startup = factory
        .reload_sandbox()
        .await
        .expect("startup reloader")
        .expect("reload startup");
    assert_eq!(startup.mode, otto_sandbox::info::SandboxMode::Off);

    let others = factory.reload_other_sandboxes().await;
    assert_eq!(others.len(), 1);
    assert_eq!(others[0].0, second_path.to_string_lossy());
    assert_eq!(
        others[0].1.as_ref().expect("reload the other").mode,
        otto_sandbox::info::SandboxMode::Off
    );

    close_sandbox(&first_host).await;
    close_sandbox(&second_host).await;
}

#[tokio::test]
async fn a_startup_workspace_without_a_sandbox_offers_no_reload() {
    let workspace = tempfile::tempdir().expect("workspace");
    let workspace_path = canonical_directory(workspace.path()).expect("canonical");
    let sessions = tempfile::tempdir().expect("sessions");
    let (factory, _host) = factory_over(&workspace_path, sessions.path());

    assert!(!factory.sandbox_reload_available());
    assert!(factory.reload_sandbox().await.is_none());
    assert!(factory.reload_other_sandboxes().await.is_empty());
}

#[tokio::test]
async fn the_diff_runner_uses_the_named_workspaces_sandbox() {
    let home = tempfile::tempdir().expect("home");
    let workspace = tempfile::tempdir().expect("workspace");
    let workspace_path = canonical_directory(workspace.path()).expect("canonical");
    let host = offline_host(home.path(), &workspace_path).await;
    let factory = factory_of(&[(&workspace_path, &host)]);

    let (executor, environment) = factory
        .diff_runner(&workspace_path.to_string_lossy())
        .await
        .expect("diff runner");
    assert!(Arc::ptr_eq(
        &executor,
        host.builder.command_executor.as_ref().expect("executor")
    ));
    assert_eq!(Some(environment), host.builder.sandbox_environment);
    assert!(factory.diff_runner("/not/loaded").await.is_none());

    close_sandbox(&host).await;
}

#[test]
fn approvals_usage_and_tasks_come_from_the_startup_workspace() {
    use otto_subagent::record::{Recorder as _, TaskContext};
    use otto_usage::Sink as _;

    let workspace = tempfile::tempdir().expect("workspace");
    let workspace_path = canonical_directory(workspace.path()).expect("canonical");
    let sessions = tempfile::tempdir().expect("sessions");
    let usage = Arc::new(otto_usage::Store::open_in_memory().expect("usage store"));
    usage
        .append(&otto_usage::UsageRecord {
            occurred_at: Utc::now().to_rfc3339(),
            context: otto_usage::Context {
                session_id: "session-1".into(),
                ..Default::default()
            },
            kind: "provider",
            usage: otto_core::model::Usage {
                input_tokens: 7,
                output_tokens: 3,
                ..Default::default()
            },
            usage_present: true,
            cached_input_tokens_present: false,
        })
        .expect("record usage");
    let tasks = Arc::new(otto_subagent::record::Store::open_in_memory().expect("task store"));
    tasks.upsert(
        &TaskContext {
            parent_session: "session-1".into(),
            ..Default::default()
        },
        &otto_subagent::tasks::Task {
            id: "t1".into(),
            status: otto_subagent::tasks::TaskStatus::Succeeded,
            created_at: Some(Utc::now()),
            ..Default::default()
        },
    );
    let mut builder = otto_assembly::fixtures::builder(&workspace_path, sessions.path());
    let shared = Arc::make_mut(&mut builder.shared);
    shared.usage = Some(usage);
    shared.task_recorder = Some(tasks);
    let host = Arc::new(WorkspaceHost {
        builder: Arc::new(builder),
        delivery_setup: None,
        reloader: None,
    });
    let factory = factory_of(&[(&workspace_path, &host)]);

    let approvals = factory.approval_service().expect("approval service");
    assert!(Arc::ptr_eq(&approvals, &host.builder.approvals));

    let summary = factory.usage_summary(Some("session-1")).expect("summary");
    assert_eq!((summary.input_tokens, summary.output_tokens), (7, 3));
    let other = factory.usage_summary(Some("session-2")).expect("summary");
    assert_eq!(other.input_tokens, 0);
    let analysis = factory.usage_analysis(7, None).expect("analysis");
    assert_eq!(analysis.daily.len(), 7);
    assert_eq!(analysis.summary.input_tokens, 7);

    let listed = factory.tasks_list(&Default::default()).expect("tasks");
    assert_eq!(listed.tasks.len(), 1);
    assert_eq!(listed.tasks[0].task_id, "t1");
    let task = factory.tasks_get("session-1", "t1").expect("task");
    assert_eq!(task.expect("recorded task").task_id, "t1");
    assert_eq!(factory.tasks_get("session-1", "t2"), Ok(None));
}

#[tokio::test]
async fn removing_an_unknown_workspace_through_the_factory_is_not_found() {
    let workspace = tempfile::tempdir().expect("workspace");
    let workspace_path = canonical_directory(workspace.path()).expect("canonical");
    let sessions = tempfile::tempdir().expect("sessions");
    let (factory, _host) = factory_over(&workspace_path, sessions.path());

    assert!(matches!(
        factory.remove_workspace("/never/added").await,
        Err(otto_http_server::WorkspaceRemoveError::NotFound)
    ));
}

#[tokio::test]
async fn delivery_status_is_reported_only_to_the_source_session() {
    let home = tempfile::tempdir().expect("home");
    let workspace = tempfile::tempdir().expect("workspace");
    let workspace_path = canonical_directory(workspace.path()).expect("canonical");
    let sessions = tempfile::tempdir().expect("sessions");
    let (mut factory, host) = factory_over(&workspace_path, sessions.path());
    assert_eq!(factory.delivery_status("source", "approval-1"), Ok(None));

    let manager = DeliveryManager::open(
        &home.path().to_string_lossy(),
        &host.builder.shared,
        CancellationToken::new(),
    )
    .expect("manager");
    let worktree = workspace_path.join(".otto/delivery-worktrees/delivery-1");
    manager
        .receipts
        .prepare(otto_delivery::ReceiptBinding {
            approval_id: "approval-1".into(),
            source_workspace: "/source".into(),
            target_repository: workspace_path.to_string_lossy().into_owned(),
            target_common_dir: workspace_path.join(".git").to_string_lossy().into_owned(),
            worktree: worktree.to_string_lossy().into_owned(),
            branch: "agent/test".into(),
            base: "a".repeat(40),
            handoff_digest: "b".repeat(64),
        })
        .expect("receipt");
    manager
        .receipts
        .begin_task("approval-1", "source", "target", &worktree)
        .expect("task");
    factory.delivery = Some(Arc::new(manager));

    let status = factory
        .delivery_status("source", "approval-1")
        .expect("status")
        .expect("task");
    assert_eq!(status.approval_id, "approval-1");
    assert_eq!(status.state, "running");
    assert_eq!(factory.delivery_status("other", "approval-1"), Ok(None));

    factory.delivery.as_ref().expect("manager").shutdown().await;
}
