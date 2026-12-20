//! Read-only controller views: sandbox and runtime info, the session file and
//! its writer lease, skills, MCP rows, restored-prompt notices and the next
//! input's identity.

use super::*;
use otto_subagent::doubles::{FakeProvider, assistant_text, match_any};

fn sandbox_control() -> Arc<FakeSandbox> {
    FakeSandbox::new(
        seatbelt_info(SandboxNetwork::Allowed),
        seatbelt_info(SandboxNetwork::Denied),
        None,
    )
    .0
}

/// A controller built like `fixtures::controller`, from a builder the test
/// prepared, with `dynamic_content` as given.
async fn controller_from(builder: Builder, dynamic_content: bool) -> Controller {
    let runtime = initial_runtime(&builder);
    let session = builder.create_session(&runtime).expect("session");
    let runner = builder
        .build_runner(&session, &runtime)
        .await
        .expect("runner");
    let info = builder.runtime_info(&runtime);
    Controller::new(builder, dynamic_content, session, runner, info)
}

#[tokio::test]
async fn sandbox_info_and_info_report_the_wired_sandbox_control() {
    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
    let controller = controller(workspace.path(), sessions.path())
        .await
        .with_sandbox_control(sandbox_control());

    assert!(controller.dynamic_content());
    assert_eq!(
        controller.sandbox_info(),
        seatbelt_info(SandboxNetwork::Allowed)
    );
    let info = controller.info();
    assert_eq!(info.sandbox, seatbelt_info(SandboxNetwork::Allowed));
    assert_eq!(info.session_id, controller.current_session().header().id);
}

#[tokio::test]
async fn a_controller_without_dynamic_content_reports_only_the_sandbox() {
    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
    let controller = controller_from(builder(workspace.path(), sessions.path()), false)
        .await
        .with_sandbox_control(sandbox_control());

    assert!(!controller.dynamic_content());
    assert_eq!(
        controller.info(),
        Info {
            sandbox: seatbelt_info(SandboxNetwork::Allowed),
            ..Info::default()
        }
    );
}

#[tokio::test]
async fn a_closed_controller_reports_the_sandbox_and_empty_views() {
    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
    let controller = controller(workspace.path(), sessions.path())
        .await
        .with_sandbox_control(sandbox_control());
    controller.close().expect("close");

    assert_eq!(
        controller.info(),
        Info {
            sandbox: seatbelt_info(SandboxNetwork::Allowed),
            ..Info::default()
        }
    );
    assert_eq!(controller.system_prompt(), "");
    assert_eq!(controller.session_file_path(), "");
    assert!(controller.session_writer_ownership().is_none());
    assert!(controller.mcp().is_empty());
}

/// A usage ledger that answers every `recorded` query with one fixed value
/// and remembers the (workspace, session) pairs it was asked for.
struct RecordingUsage {
    recorded: otto_usage::RecordedUsage,
    queries: Mutex<Vec<(String, String)>>,
}

impl otto_usage::Sink for RecordingUsage {
    fn append(&self, _: &otto_usage::UsageRecord) -> otto_usage::Result<()> {
        Ok(())
    }
}

impl otto_usage::repository::UsageRepository for RecordingUsage {
    fn summary(&self, _: Option<&str>) -> otto_usage::Result<otto_usage::Summary> {
        Ok(otto_usage::Summary::default())
    }

    fn recorded(
        &self,
        workspace: &str,
        session: &str,
    ) -> otto_usage::Result<Option<otto_usage::RecordedUsage>> {
        self.queries
            .lock()
            .unwrap()
            .push((workspace.to_string(), session.to_string()));
        Ok(Some(self.recorded))
    }

    fn daily(&self, _: u16, _: Option<&str>) -> otto_usage::Result<otto_usage::Analysis> {
        Ok(otto_usage::Analysis::default())
    }
}

#[tokio::test]
async fn info_with_recorded_usage_adds_the_ledger_snapshot_of_the_current_session() {
    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
    let recorded = otto_usage::RecordedUsage {
        main: otto_usage::TokenPair {
            input: 120,
            output: 30,
        },
        total: otto_usage::TokenPair {
            input: 120,
            output: 30,
        },
        ..otto_usage::RecordedUsage::default()
    };
    let usage = Arc::new(RecordingUsage {
        recorded,
        queries: Mutex::new(Vec::new()),
    });
    let mut builder = builder(workspace.path(), sessions.path());
    builder.shared_mut().usage = Some(usage.clone());
    let controller = controller_from(builder, true).await;

    let info = controller.info();
    assert!(!info.session_id.is_empty());
    assert_eq!(
        controller.info_with_recorded_usage(),
        Info {
            recorded_usage: Some(recorded),
            ..info.clone()
        }
    );
    assert_eq!(
        *usage.queries.lock().unwrap(),
        vec![(info.workspace, info.session_id)]
    );
}

#[tokio::test]
async fn auth_path_is_the_captured_credential_path() {
    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
    let auth_path = workspace
        .path()
        .join("auth")
        .join("chatgpt.json")
        .to_string_lossy()
        .into_owned();
    let mut builder = builder(workspace.path(), sessions.path());
    builder.shared_mut().auth_path = auth_path.clone();
    let controller = controller_from(builder, true).await;

    assert_eq!(controller.auth_path(), auth_path);
}

#[tokio::test]
async fn session_file_path_and_writer_ownership_name_the_current_session_store() {
    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
    let controller = controller(workspace.path(), sessions.path()).await;
    let session = controller.current_session();
    session.append(user("hello")).await.expect("append");

    let path = controller.session_file_path();
    assert!(!path.is_empty());
    assert_eq!(path, session.path());
    assert_eq!(path, controller.info().session_path);
    assert!(Path::new(&path).is_file(), "{path}");

    let ownership = controller
        .session_writer_ownership()
        .expect("the session store holds a writer lease");
    let lease = session.lease().expect("lease");
    assert!(std::ptr::addr_eq(
        Arc::as_ptr(&ownership),
        Arc::as_ptr(&lease)
    ));
}

#[tokio::test]
async fn system_prompt_is_the_prompt_the_current_runner_was_built_with() {
    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
    let controller = controller(workspace.path(), sessions.path()).await;
    let expected = controller
        .runner()
        .expect("runner")
        .system_prompt()
        .to_string();

    assert!(!expected.is_empty());
    assert_eq!(controller.system_prompt(), expected);
}

fn skill_names(catalog: &otto_skill::Catalog) -> Vec<String> {
    let mut names: Vec<String> = catalog
        .skills()
        .iter()
        .map(|skill| skill.name.clone())
        .collect();
    names.sort();
    names
}

#[tokio::test]
async fn skill_views_separate_the_active_catalog_from_discovered_and_disabled_skills() {
    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
    otto_assembly::fixtures::write_skill(workspace.path(), "alpha-skill", "Alpha", "Alpha body.");
    otto_assembly::fixtures::write_skill(workspace.path(), "beta-skill", "Beta", "Beta body.");
    let (discovered, warnings) =
        otto_skill::Catalog::discover(&[workspace.path().join(".otto").join("skills")]);
    assert!(warnings.is_empty(), "{warnings:?}");
    let active = discovered.without_names(&["beta-skill".to_string()].into_iter().collect());
    let builder = builder(workspace.path(), sessions.path());
    let runtime = initial_runtime(&builder);
    let session = builder.create_session(&runtime).expect("session");
    let mut runner = Runner::scripted(
        session.clone(),
        FakeProvider::new(),
        Arc::new(otto_subagent::tasks::Tasks::new()),
    );
    runner.install_skill_catalogs(active, discovered);
    let info = builder.runtime_info(&runtime);
    let controller = Controller::new(builder, true, session, runner, info);
    std::fs::write(
        controller.config_path(),
        "[skills]\ndisabled = [\"beta-skill\"]\n",
    )
    .expect("config");

    assert_eq!(skill_names(&controller.skills()), ["alpha-skill"]);
    assert_eq!(
        skill_names(&controller.discovered_skills()),
        ["alpha-skill", "beta-skill"]
    );
    let manager = controller.managed_skills().expect("managed skills");
    assert!(manager.global_enabled);
    let mut rows: Vec<(String, bool, bool)> = manager
        .skills
        .iter()
        .map(|row| (row.skill.name.clone(), row.enabled, row.loaded))
        .collect();
    rows.sort();
    assert_eq!(
        rows,
        [
            ("alpha-skill".to_string(), true, true),
            ("beta-skill".to_string(), false, false),
        ]
    );
}

#[tokio::test]
async fn mcp_lists_one_status_row_per_configured_server() {
    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
    let mut builder = builder(workspace.path(), sessions.path());
    // A disabled server is reported as `Disabled` without a connection attempt.
    builder.mcp = otto_config::McpRuntime {
        enabled: true,
        call_timeout_secs: 5,
        connect_timeout_secs: 1,
        servers: vec![otto_config::McpServerRuntime {
            name: "fixture-server".to_string(),
            enabled: false,
            transport: otto_config::McpTransport::Stdio {
                command: "otto-mcp-test-nonexistent-command".to_string(),
                args: Vec::new(),
                env: Vec::new(),
                cwd: ".".to_string(),
            },
            secrets: Vec::new(),
        }],
    };
    let controller = controller_from(builder, true).await;

    let rows = controller.mcp();
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0].name, "fixture-server");
    assert_eq!(rows[0].transport, "stdio");
    assert_eq!(rows[0].state, otto_mcp::ServerState::Disabled);
}

#[tokio::test]
async fn resumes_interrupted_turn_is_true_only_after_a_turn_without_an_end() {
    use otto_transcript::{TURN_CUSTOM_TYPE, TurnRecord, TurnTrigger, encode_turn_record};

    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
    let controller = controller(workspace.path(), sessions.path()).await;
    assert!(!controller.resumes_interrupted_turn());

    let session = controller.current_session();
    session.append(user("earlier request")).await.expect("user");
    session
        .append_custom(
            TURN_CUSTOM_TYPE,
            &encode_turn_record(&TurnRecord::started("t1", TurnTrigger::User, 1, None)),
        )
        .await
        .expect("turn record");
    assert!(controller.resumes_interrupted_turn());
}

fn queued_prompt(input_id: &str, text: &str) -> turn_queue::QueuedPrompt {
    turn_queue::QueuedPrompt {
        input_id: input_id.to_string(),
        turn_id: String::new(),
        text: text.to_string(),
        channel: None,
        origin: None,
        image_dropped: false,
        input_provenance: None,
    }
}

#[tokio::test]
async fn announce_restored_prompts_queues_one_notice_keyed_by_the_first_prompt() {
    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
    let controller = controller(workspace.path(), sessions.path()).await;
    let prompts = [
        queued_prompt("queued-a", "first"),
        queued_prompt("queued-b", "second"),
    ];

    controller.announce_restored_prompts(&prompts);
    controller.announce_restored_prompts(&prompts);

    let tasks = controller.subagent_tasks().expect("tasks");
    let queued: Vec<_> = tasks
        .notifications()
        .queued()
        .into_iter()
        .map(|entry| entry.notification)
        .collect();
    assert_eq!(queued.len(), 1, "{queued:?}");
    assert_eq!(queued[0].id, "restored:queued-a");
    assert_eq!(
        queued[0].text,
        "Otto stopped before 2 queued prompts could run. They now run in the order they were queued, starting with the next message."
    );
}

#[tokio::test]
async fn the_next_user_message_carries_the_recorded_input_id_and_provenance() {
    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
    let provider = FakeProvider::new();
    provider.add_route(
        match_any,
        vec![assistant_text("done", otto_core::model::Usage::default())],
    );
    let home = workspace.path().to_string_lossy().into_owned();
    let _provider_guard = otto_assembly::fixtures::register_provider(home, provider.clone());
    let controller = controller(workspace.path(), sessions.path()).await;
    let provenance = otto_core::model::InputProvenance::local(otto_core::model::InputSource::Tui);

    controller.set_next_input_id(Some("client-input-1".to_string()));
    controller.set_next_input_provenance(Some(provenance));
    let stop = controller
        .run_with_approvals(
            Step::Text("hello"),
            &mut |_| {},
            &CancellationToken::new(),
            |_| async { ApprovalDecision::Deny },
        )
        .await
        .expect("turn");
    assert_eq!(stop, Stop::EndTurn);

    let user_message = controller
        .current_session()
        .messages()
        .into_iter()
        .find(|message| message.role == otto_core::model::Role::User && message.text() == "hello")
        .expect("user message");
    assert_eq!(user_message.input_id, "client-input-1");
    assert_eq!(user_message.input_provenance, Some(provenance));
}
