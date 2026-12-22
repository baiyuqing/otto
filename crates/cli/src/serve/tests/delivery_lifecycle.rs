//! Delivery preflight cancellation, start, terminal state and shutdown tests,
//! including one run in a real Git worktree with a scripted provider.

use super::*;
use otto_delivery::Service as _;
use std::sync::atomic::{AtomicBool, Ordering};

/// A target run that ends with `outcome` and records that it was closed.
struct ScriptedRun {
    worktree: String,
    outcome: Result<String, String>,
    closed: Arc<AtomicBool>,
}

#[async_trait]
impl DeliveryRun for ScriptedRun {
    fn target_session(&self) -> String {
        "target-session".into()
    }

    fn worktree(&self) -> String {
        self.worktree.clone()
    }

    async fn run_frozen(
        &self,
        _prompt: &str,
        _cancel: &CancellationToken,
    ) -> Result<String, String> {
        self.outcome.clone()
    }

    async fn close(self: Box<Self>) {
        self.closed.store(true, Ordering::SeqCst);
    }
}

fn source_session() -> otto_assembly::builder::SharedSession {
    otto_assembly::builder::SharedSession::memory(otto_transcript::Header {
        id: "source-session".into(),
        workspace: "/source".into(),
        ..otto_transcript::Header::default()
    })
}

fn preview_of(target: &Path, base: &str) -> otto_delivery::Preview {
    otto_delivery::Preview {
        source_workspace: "/source".into(),
        plan: otto_delivery::plan(
            otto_delivery::Target {
                repository: target.to_path_buf(),
                common_dir: target.join(".git"),
            },
            "delivery-1",
            "agent/test".into(),
        )
        .expect("plan"),
        base: base.into(),
        handoff: otto_delivery::handoff("ship the design", [("ref".into(), "text".into())])
            .expect("handoff"),
    }
}

/// A delivery manager with approval `approval-1` bound to `source` and
/// prepared around a scripted target run. The directories stay alive as long
/// as the value.
struct Prepared {
    manager: DeliveryManager,
    receipt: otto_delivery::Receipt,
    source: otto_assembly::builder::SharedSession,
    closed: Arc<AtomicBool>,
    _host: Arc<WorkspaceHost>,
    _directories: [tempfile::TempDir; 3],
}

async fn prepared_run(outcome: Result<String, String>) -> Prepared {
    let directories = [(); 3].map(|()| tempfile::tempdir().expect("directory"));
    let [home, target, sessions] = &directories;
    let target_path = canonical_directory(target.path()).expect("canonical");
    let host = dummy_host(&target_path, sessions.path());
    let manager = DeliveryManager::open(
        &home.path().to_string_lossy(),
        &host.builder.shared,
        CancellationToken::new(),
    )
    .expect("manager");
    let source = source_session();
    manager
        .bind_source_session("approval-1", source.clone())
        .expect("bind source");
    let preview = preview_of(&target_path, &"a".repeat(40));
    let closed = Arc::new(AtomicBool::new(false));
    manager
        .service
        .inject_ready_run(
            "approval-1",
            Box::new(ScriptedRun {
                worktree: preview.plan.path.to_string_lossy().into_owned(),
                outcome,
                closed: Arc::clone(&closed),
            }),
        )
        .expect("inject run");
    let receipt = manager
        .service
        .prepare("approval-1", &preview)
        .await
        .expect("prepare");
    Prepared {
        manager,
        receipt,
        source,
        closed,
        _host: host,
        _directories: directories,
    }
}

#[tokio::test]
async fn a_failed_target_run_is_recorded_and_reported_as_failed() {
    let fixture = prepared_run(Err("provider failed".into())).await;
    let before = Utc::now();

    fixture
        .manager
        .service
        .start(&fixture.receipt, &CancellationToken::new())
        .await
        .expect("terminal lifecycle");

    let status = fixture
        .manager
        .status("source-session", "approval-1")
        .expect("status")
        .expect("task");
    assert_eq!(status.state, otto_delivery::TaskState::Failed);
    assert_eq!(status.error, "provider failed");
    assert!(fixture.closed.load(Ordering::SeqCst));
    let notice = fixture.source.messages().pop().expect("source notice");
    assert_eq!(
        notice.text(),
        "Delivery task approval-1 did not complete: provider failed"
    );
    assert!(notice.created_at >= before, "{}", notice.created_at);
}

#[tokio::test]
async fn a_cancelled_target_run_is_recorded_and_reported_as_canceled() {
    let fixture = prepared_run(Err("stopped".into())).await;
    let cancel = CancellationToken::new();
    cancel.cancel();

    fixture
        .manager
        .service
        .start(&fixture.receipt, &cancel)
        .await
        .expect("terminal lifecycle");

    let status = fixture
        .manager
        .status("source-session", "approval-1")
        .expect("status")
        .expect("task");
    assert_eq!(status.state, otto_delivery::TaskState::Canceled);
    assert_eq!(
        fixture
            .source
            .messages()
            .pop()
            .expect("source notice")
            .text(),
        "Delivery task approval-1 was canceled."
    );
}

#[tokio::test]
async fn a_changed_base_revision_stops_the_start_before_the_target_runs() {
    let mut fixture = prepared_run(Ok("must not run".into())).await;
    fixture.receipt.base = "b".repeat(40);

    let error = fixture
        .manager
        .service
        .start(&fixture.receipt, &CancellationToken::new())
        .await
        .expect_err("changed base");

    assert_eq!(
        error,
        "delivery receipt binding changed before worktree setup"
    );
    assert_eq!(
        fixture.manager.status("source-session", "approval-1"),
        Ok(None)
    );
    assert!(fixture.source.messages().is_empty());
}

#[tokio::test]
async fn shutdown_closes_registered_target_runs() {
    let home = tempfile::tempdir().expect("home");
    let (_factory, host) = factory_over(
        &canonical_directory(home.path()).expect("canonical"),
        home.path(),
    );
    let manager = DeliveryManager::open(
        &home.path().to_string_lossy(),
        &host.builder.shared,
        CancellationToken::new(),
    )
    .expect("manager");
    let closed = Arc::new(AtomicBool::new(false));
    manager.service.runtimes.lock().unwrap().insert(
        "approval-1".into(),
        Box::new(ScriptedRun {
            worktree: String::new(),
            outcome: Ok(String::new()),
            closed: Arc::clone(&closed),
        }),
    );

    manager.shutdown().await;

    assert!(closed.load(Ordering::SeqCst));
    assert!(manager.service.runtimes.lock().unwrap().is_empty());
}

/// The request's own token stops the preflight while the server keeps
/// running.
#[tokio::test]
async fn a_cancelled_request_stops_the_target_preflight() {
    let home = tempfile::tempdir().expect("home");
    let target = canonical_directory(home.path()).expect("canonical");
    let (factory, host) = factory_over(&target, home.path());
    let broker = DeliveryBroker::new(&host.builder.shared, CancellationToken::new());
    broker.attach_workspaces(&factory.workspaces);
    let cancel = CancellationToken::new();
    cancel.cancel();

    let error = otto_delivery::Preflight::preview(
        &broker,
        "/source",
        &otto_delivery::Request {
            target: target.to_string_lossy().into_owned(),
            objective: "ship".into(),
            branch: None,
            source_refs: Vec::new(),
        },
        &cancel,
    )
    .await
    .expect_err("cancelled");

    assert_eq!(error, "delivery target preflight cancelled");
}

/// Runs `git` in `directory` without the user's or the system's Git
/// configuration and returns its standard output.
fn git(directory: &Path, environment: &[String], arguments: &[&str]) -> String {
    let output = std::process::Command::new("git")
        .args(arguments)
        .current_dir(directory)
        .env_clear()
        .envs(environment.iter().filter_map(|entry| entry.split_once('=')))
        .output()
        .expect("run git");
    assert!(
        output.status.success(),
        "git {arguments:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout)
        .expect("utf-8")
        .trim()
        .to_string()
}

#[tokio::test]
async fn a_delivery_runs_its_target_session_in_a_new_git_worktree() {
    use otto_subagent::doubles::{FakeProvider, assistant_text, last_user_text, match_any};

    let home = tempfile::tempdir().expect("home");
    let target = tempfile::tempdir().expect("target");
    let target_path = canonical_directory(target.path()).expect("canonical");
    let environment = vec![
        format!("PATH={}", std::env::var("PATH").expect("PATH")),
        format!("HOME={}", home.path().display()),
        "GIT_CONFIG_NOSYSTEM=1".to_string(),
        "GIT_CONFIG_GLOBAL=/dev/null".to_string(),
    ];
    git(
        &target_path,
        &environment,
        &["init", "--quiet", "--template="],
    );
    git(
        &target_path,
        &environment,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.test",
            "commit",
            "--quiet",
            "--allow-empty",
            "--message",
            "base",
        ],
    );
    let base = git(&target_path, &environment, &["rev-parse", "HEAD"]);

    let shared = otto_assembly::fixtures::shared_with_offline_sandbox(home.path());
    let provider = FakeProvider::new();
    provider.add_route(
        match_any,
        vec![assistant_text(
            "target finished the design",
            Default::default(),
        )],
    );
    let registration =
        otto_assembly::fixtures::register_provider(shared.home.clone(), provider.clone());
    let executor = otto_sandbox::Executor::new(
        Arc::new(otto_sandbox::direct::DirectDriver::new()),
        otto_sandbox::Policy {
            filesystem: otto_sandbox::FilesystemMode::Unconfined,
            network: otto_sandbox::NetworkMode::Allow,
        },
        &target_path,
    )
    .expect("executor");
    let host = Arc::new(WorkspaceHost {
        builder: Arc::new(otto_assembly::fixtures::builder(&target_path, home.path())),
        delivery_setup: Some(DeliverySetupCapability {
            executor: Arc::new(executor),
            environment,
        }),
        reloader: None,
    });
    let workspaces = Arc::new(Workspaces {
        startup: target_path.to_string_lossy().into_owned(),
        startup_host: host,
        roots: Vec::new(),
        config_path: PathBuf::new(),
        loaded: Default::default(),
    });
    let manager =
        DeliveryManager::open(&shared.home, &shared, CancellationToken::new()).expect("manager");
    manager.attach_workspaces(&workspaces);
    let source = source_session();
    manager
        .bind_source_session("approval-1", source.clone())
        .expect("bind source");
    let preview = preview_of(&target_path, &base);
    let worktree = preview.plan.path.clone();

    let receipt = manager
        .service
        .prepare("approval-1", &preview)
        .await
        .expect("prepare");
    manager
        .service
        .start(&receipt, &CancellationToken::new())
        .await
        .expect("start");

    assert_eq!(
        git(
            &worktree,
            &[format!("PATH={}", std::env::var("PATH").unwrap())],
            &["rev-parse", "HEAD"]
        ),
        base
    );
    let task = manager
        .receipts
        .task("approval-1")
        .expect("read task")
        .expect("task");
    assert_eq!(task.state, otto_delivery::TaskState::Succeeded);
    assert_eq!(task.result, "target finished the design");
    assert_eq!(task.worktree, worktree.to_string_lossy());
    assert!(
        sessionfs::is_session_id(&task.target_session),
        "{}",
        task.target_session
    );
    assert_eq!(
        source.messages().pop().expect("source notice").text(),
        "Delivery task approval-1 completed. target finished the design"
    );
    let requests = provider.requests();
    assert_eq!(requests.len(), 1);
    assert!(last_user_text(&requests[0]).contains("ship the design"));

    // Closing the target run unregisters its approval reviewer, the last
    // owner of the provider besides this test.
    drop(registration);
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while Arc::strong_count(&provider) > 1 {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the closed target run releases its provider");
}
