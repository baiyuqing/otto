use super::{Reply, Request};
use otto_core::{memory as port, operation::OperationControl};
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct Recorder {
    requests: Mutex<Vec<port::RememberRequest>>,
    observations: Mutex<usize>,
    outcome: Mutex<Option<(port::Completion, port::ItemState)>>,
    close_on_remember: Mutex<Option<Arc<dyn otto_session::SessionHandle>>>,
}

#[async_trait::async_trait]
impl port::MemoryService for Recorder {
    fn describe(&self) -> port::ServiceDescription {
        let mut description = port::ServiceDescription::new("recorder".into());
        description
            .capabilities
            .push(port::Capability::new(port::Operation::Recall));
        let mut capability = port::Capability::new(port::Operation::Remember);
        capability.supports_delegated_learning = true;
        capability.effects = vec![port::Effect::ChangeMemory];
        description.capabilities.push(capability);
        description
    }
    async fn observe(
        &self,
        _: &port::ObserveRequest,
        _: &dyn OperationControl,
    ) -> port::Result<port::Receipt> {
        *self.observations.lock().unwrap() += 1;
        Err(port::Error::new(port::ErrorKind::Unsupported))
    }
    async fn recall(
        &self,
        _: &port::RecallRequest,
        _: &dyn OperationControl,
    ) -> port::Result<port::RecallResult> {
        Err(port::Error::new(port::ErrorKind::Unsupported))
    }
    async fn remember(
        &self,
        request: &port::RememberRequest,
        _: &dyn OperationControl,
    ) -> port::Result<port::Receipt> {
        self.requests.lock().unwrap().push(request.clone());
        if let Some(session) = self.close_on_remember.lock().unwrap().take() {
            session.close().unwrap();
        }
        let (completion, state) = self
            .outcome
            .lock()
            .unwrap()
            .unwrap_or((port::Completion::Complete, port::ItemState::Applied));
        Ok(port::Receipt {
            request_id: request.request_id.clone(),
            admission: port::Admission::Acknowledged,
            completion,
            visibility: port::Visibility::Unknown,
            items: vec![port::ItemOutcome {
                reference: Some(port::MemoryRef {
                    service: "recorder".into(),
                    scope: request.context.write_scope.clone().unwrap(),
                    id: "item-1".into(),
                    revision: None,
                }),
                state,
                reason: None,
            }],
            forget_coverage: None,
        })
    }
}

async fn controller_with_service(service: Arc<Recorder>) -> crate::Controller {
    controller_with_wired_service(service, true).await
}

/// [`controller_with_service`] whose memory wiring reports `usable`.
async fn controller_with_wired_service(service: Arc<Recorder>, usable: bool) -> crate::Controller {
    let workspace = tempfile::tempdir().unwrap().keep();
    let sessions = tempfile::tempdir().unwrap().keep();
    let mut builder = otto_assembly::fixtures::builder(&workspace, &sessions);
    builder.workspace_scope = otto_memory::Scope {
        namespace: "workspace".into(),
        id: "w1".into(),
    };
    otto_assembly::fixtures::memory_injection::inject_memory(
        &mut builder,
        &otto_assembly::fixtures::memory_injection::MemoryInjection::new(
            service,
            port::Scope {
                namespace: "user".into(),
                id: "u1".into(),
            },
        ),
    );
    builder.shared_mut().memory.usable = usable;
    let runtime = otto_assembly::fixtures::initial_runtime(&builder);
    let session = builder.create_session(&runtime).unwrap();
    let runner = builder.build_runner(&session, &runtime).await.unwrap();
    let info = builder.runtime_info(&runtime);
    crate::Controller::new(builder, true, session, runner, info)
}

#[tokio::test(flavor = "multi_thread")]
async fn remember_reaches_the_memory_service() {
    let service = Arc::new(Recorder::default());
    let controller = controller_with_service(service.clone()).await;
    let run = |args: &'static str| {
        let controller = &controller;
        move || controller.management(Request::parse("remember", args).unwrap())
    };
    let line = match run("--scope user --kind fact --key name hello")() {
        Ok(Reply::MemoryServiceResult { text, .. }) => text,
        other => panic!("expected a notice, got {:?}", other.map(|_| ())),
    };
    assert_eq!(line, "remembered item-1 (scope=user/u1, state=applied)");
    assert!(matches!(
        run("plain text")(),
        Ok(Reply::MemoryServiceResult { .. })
    ));
    assert!(matches!(run("--scope team x")(), Ok(Reply::Usage(_))));
    assert!(matches!(
        run("--scope organization use tabs")(),
        Ok(Reply::Usage(_))
    ));
    let requests = service.requests.lock().unwrap();
    assert_eq!(requests.len(), 2);
    let user = &requests[0];
    assert_eq!(user.context.origin, port::Origin::Human);
    assert_eq!(
        user.context.write_scope,
        Some(user.context.scopes[0].clone())
    );
    assert_eq!(user.metadata["kind"], "fact");
    assert_eq!(user.metadata["key"], "name");
    assert_eq!(user.key.as_deref(), Some("name"));
    assert!(matches!(&user.content, port::Content::Text(text) if text == "hello"));
    // The client narrows the context to the scope it writes.
    assert_eq!(user.context.scopes.len(), 1);
    let workspace = &requests[1];
    assert_eq!(workspace.context.scopes.len(), 1);
    assert_eq!(workspace.context.scopes[0].namespace, "workspace");
    assert_eq!(
        workspace.context.write_scope,
        Some(workspace.context.scopes[0].clone())
    );
}

#[test]
fn task_parser_unifies_list_detail_and_cancel() {
    assert!(matches!(Request::parse("task", ""), Ok(Request::Tasks)));
    assert!(matches!(
        Request::parse("task", "review"),
        Ok(Request::Task(id)) if id == "review"
    ));
    assert!(matches!(
        Request::parse("task", "cancel review"),
        Ok(Request::TaskCancel(id)) if id == "review"
    ));
    assert!(matches!(Request::parse("tasks", ""), Ok(Request::Tasks)));
}

#[test]
fn remember_parser_preserves_text_and_defaults() {
    assert!(matches!(
        Request::parse("remember", "--scope user --kind fact --key name hello  there"),
        Ok(Request::Remember { scope, kind, key, text })
            if scope == "user" && kind == "fact" && key == "name" && text == "hello  there"
    ));
    assert!(matches!(
        Request::parse("remember", "hello"),
        Ok(Request::Remember { scope, kind, .. }) if scope == "workspace" && kind == "note"
    ));
}

#[test]
fn removed_reflection_commands_are_unavailable() {
    assert!(Request::parse("reflect", "list").is_err());
    assert!(Request::parse("reflect", "show run-1").is_err());
    assert!(Request::parse("skill", "revert example").is_err());
}

#[test]
fn the_memory_management_commands_are_removed() {
    assert!(Request::parse("memory", "list").is_err());
    assert!(Request::parse("remember", "--review-in 7d text").is_ok());
    assert!(Request::parse("remember", "").is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn plugin_receipts_preserve_failed_unknown_and_incomplete_outcomes() {
    use otto_transcript::local_command::LocalCommandStatus;
    let service = Arc::new(Recorder::default());
    let controller = controller_with_service(service.clone()).await;
    for (completion, state, expected) in [
        (
            port::Completion::Complete,
            port::ItemState::Applied,
            LocalCommandStatus::Success,
        ),
        (
            port::Completion::Failed,
            port::ItemState::Failed,
            LocalCommandStatus::Error,
        ),
        (
            port::Completion::Unknown,
            port::ItemState::Unknown,
            LocalCommandStatus::Pending,
        ),
        // An unknown completion is pending even when every item applied.
        (
            port::Completion::Unknown,
            port::ItemState::Applied,
            LocalCommandStatus::Pending,
        ),
        (
            port::Completion::Partial,
            port::ItemState::Failed,
            LocalCommandStatus::Error,
        ),
        (
            port::Completion::Partial,
            port::ItemState::Unknown,
            LocalCommandStatus::Pending,
        ),
        (
            port::Completion::Pending,
            port::ItemState::Applied,
            LocalCommandStatus::Pending,
        ),
        (
            port::Completion::Running,
            port::ItemState::Applied,
            LocalCommandStatus::Pending,
        ),
    ] {
        *service.outcome.lock().unwrap() = Some((completion, state));
        controller
            .memory_command("remember", "test outcome")
            .unwrap();
        assert_eq!(
            controller.info().local_commands.last().unwrap().status,
            expected
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn failed_pending_receipt_append_prevents_plugin_execution() {
    let service = Arc::new(Recorder::default());
    let controller = controller_with_service(service.clone()).await;
    controller.current_session().handle().close().unwrap();
    let error = controller
        .memory_command("remember", "must not execute")
        .unwrap_err();
    assert!(error.message.contains("receipt persistence failed"));
    assert!(service.requests.lock().unwrap().is_empty());
    assert!(controller.info().local_commands.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn failed_terminal_receipt_append_reports_unresolved_plugin_execution() {
    use otto_transcript::local_command::LocalCommandStatus;
    let service = Arc::new(Recorder::default());
    let controller = controller_with_service(service.clone()).await;
    *service.close_on_remember.lock().unwrap() =
        Some(controller.current_session().handle().clone());
    let error = controller
        .memory_command("remember", "executed once")
        .unwrap_err();
    assert!(error.message.contains("receipt persistence failed"));
    assert!(error.message.contains("reconcile before retrying"));
    assert_eq!(service.requests.lock().unwrap().len(), 1);
    let receipts = controller.info().local_commands;
    assert_eq!(receipts.len(), 1);
    assert_eq!(receipts[0].status, LocalCommandStatus::Pending);
}

#[tokio::test(flavor = "multi_thread")]
async fn local_commands_do_not_trigger_turn_observation_or_inherited_context() {
    use otto_transcript::Session;
    let service = Arc::new(Recorder::default());
    let controller = controller_with_service(service.clone()).await;
    let controller = Arc::new(controller);
    let before = controller.current_session().model_messages();
    let task_controller = controller.clone();
    tokio::task::spawn_blocking(move || {
        task_controller
            .memory_command("remember", "--scope user human-only-command")
            .unwrap();
        assert!(task_controller.memory_command("remember", "").is_err());
    })
    .await
    .unwrap();
    assert_eq!(
        *service.observations.lock().unwrap(),
        0,
        "human commands must not trigger automatic learning"
    );
    assert_eq!(
        controller.current_session().model_messages(),
        before,
        "provider and inherited child snapshot must not change"
    );
    assert!(controller.history().is_empty());
    assert_eq!(controller.info().local_commands.len(), 2);
}

#[test]
fn management_error_display_is_its_message() {
    use super::{ManagementError, ManagementErrorKind};

    assert_eq!(
        ManagementError::unavailable().to_string(),
        "memory is not available"
    );
    let error = ManagementError::new(ManagementErrorKind::Invalid, "unknown memory id: m-1");
    assert_eq!(error.to_string(), "unknown memory id: m-1");
    assert_eq!(
        format!("remember failed: {error}"),
        "remember failed: unknown memory id: m-1"
    );
}

#[test]
fn skill_parser_maps_list_detail_and_preference_requests() {
    let usage = "usage: /skill | /skill <name> | /skill set <name> enabled|disabled";
    assert!(matches!(Request::parse("skill", ""), Ok(Request::Skills)));
    assert!(matches!(
        Request::parse("skill", "reviewer"),
        Ok(Request::SkillDetail(name)) if name == "reviewer"
    ));
    assert!(matches!(
        Request::parse("skill", "set reviewer enabled"),
        Ok(Request::SkillSet { name, enabled: true }) if name == "reviewer"
    ));
    assert!(matches!(
        Request::parse("skill", "set reviewer disabled"),
        Ok(Request::SkillSet { name, enabled: false }) if name == "reviewer"
    ));
    for args in ["set reviewer maybe", "reviewer extra", "set reviewer"] {
        assert_eq!(
            Request::parse("skill", args).unwrap_err(),
            usage,
            "/skill {args}"
        );
    }
}

#[test]
fn mcp_timers_and_task_parsers_reject_extra_arguments_with_their_usage() {
    assert!(matches!(Request::parse("mcp", ""), Ok(Request::McpStatus)));
    assert_eq!(Request::parse("mcp", "all").unwrap_err(), "usage: /mcp");
    assert!(matches!(Request::parse("timers", ""), Ok(Request::Timers)));
    assert!(matches!(
        Request::parse("timers", "cancel t-1"),
        Ok(Request::TimerCancel(id)) if id == "t-1"
    ));
    for args in ["t-1", "cancel", "cancel t-1 t-2"] {
        assert_eq!(
            Request::parse("timers", args).unwrap_err(),
            "usage: /timers [cancel <id>]",
            "/timers {args}"
        );
    }
    // `cancel` alone names no task: it is the usage error, not a task id.
    assert_eq!(
        Request::parse("task", "cancel").unwrap_err(),
        "usage: /task [<id|name> | cancel <id|name>]"
    );
    assert_eq!(
        Request::parse("tasks", "review").unwrap_err(),
        "usage: /tasks"
    );
    assert_eq!(
        Request::parse("bogus", "").unwrap_err(),
        "unknown management command: bogus"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn remember_refuses_an_unusable_memory_wiring_without_calling_the_service() {
    let service = Arc::new(Recorder::default());
    let controller = controller_with_wired_service(service.clone(), false).await;
    let error = controller
        .management(Request::parse("remember", "hello").unwrap())
        .unwrap_err();
    assert_eq!(error, "memory is not available");
    assert!(service.requests.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn remember_receipts_record_the_command_parameters_and_summary_but_not_the_text() {
    use otto_transcript::local_command::LocalCommandStatus;
    let service = Arc::new(Recorder::default());
    let controller = controller_with_service(service.clone()).await;
    controller
        .management(
            Request::parse("remember", "--scope user --kind fact --key name hello").unwrap(),
        )
        .unwrap();
    let receipts = controller.info().local_commands;
    assert_eq!(receipts.len(), 1);
    let receipt = &receipts[0];
    assert_eq!(receipt.command, "/remember");
    assert_eq!(receipt.parameters, r#"scope="user" kind=fact key=name"#);
    assert!(!receipt.parameters.contains("hello"));
    assert_eq!(receipt.status, LocalCommandStatus::Success);
    assert_eq!(
        receipt.summary,
        "remembered item-1 (scope=user/u1, state=applied)"
    );

    // An unknown scope is a usage reply: an error receipt with a fixed summary.
    assert!(matches!(
        controller.management(Request::parse("remember", "--scope team x").unwrap()),
        Ok(Reply::Usage(text)) if text == r#"unknown scope "team", want user or workspace"#
    ));
    let receipts = controller.info().local_commands;
    assert_eq!(receipts.len(), 2);
    let usage = &receipts[1];
    assert_eq!(usage.parameters, r#"scope="team" kind=note key="#);
    assert_eq!(usage.status, LocalCommandStatus::Error);
    assert_eq!(usage.summary, "invalid command");
}

#[tokio::test]
async fn requests_other_than_remember_leave_no_local_command_receipt() {
    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let controller = crate::fixtures::controller(workspace.path(), sessions.path()).await;
    assert!(matches!(
        controller.management(Request::Tasks),
        Ok(Reply::Tasks(rows)) if rows.is_empty()
    ));
    assert!(matches!(
        controller.management(Request::McpStatus),
        Ok(Reply::McpStatus(_))
    ));
    assert!(controller.info().local_commands.is_empty());
}

#[tokio::test]
async fn skill_set_writes_the_disabled_preference_of_the_named_skill() {
    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let controller = crate::fixtures::controller(workspace.path(), sessions.path()).await;
    // A configuration file outside the default location must exist to be edited.
    std::fs::write(controller.config_path(), "").unwrap();
    let disabled_names = |controller: &crate::Controller| -> Vec<String> {
        let text = std::fs::read_to_string(controller.config_path()).unwrap();
        let table: toml::Table = toml::from_str(&text).unwrap();
        table["skills"]["disabled"]
            .as_array()
            .unwrap()
            .iter()
            .map(|value| value.as_str().unwrap().to_owned())
            .collect()
    };
    let reply = controller
        .management(Request::SkillSet {
            name: "reviewer".into(),
            enabled: false,
        })
        .unwrap();
    assert!(matches!(
        reply,
        Reply::SkillSet(text) if text == "skill reviewer preference is disabled; restart Otto to apply the active catalog (activation also requires [skills].enabled = true)"
    ));
    assert_eq!(disabled_names(&controller), ["reviewer"]);
    let reply = controller
        .management(Request::SkillSet {
            name: "reviewer".into(),
            enabled: true,
        })
        .unwrap();
    assert!(matches!(
        reply,
        Reply::SkillSet(text) if text.starts_with("skill reviewer preference is enabled;")
    ));
    assert!(disabled_names(&controller).is_empty());
}
