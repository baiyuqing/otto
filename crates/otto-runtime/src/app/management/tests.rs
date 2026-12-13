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
                    organization_id: request.context.organization_id.clone(),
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

async fn controller_with_service(service: Arc<Recorder>) -> crate::app::Controller {
    let workspace = tempfile::tempdir().unwrap().keep();
    let sessions = tempfile::tempdir().unwrap().keep();
    let mut builder = crate::fixtures::builder(&workspace, &sessions);
    builder.workspace_scope = crate::memory::Scope {
        namespace: "workspace".into(),
        id: "w1".into(),
    };
    crate::fixtures::memory_injection::inject_memory(
        &mut builder,
        &crate::fixtures::memory_injection::MemoryInjection::new(
            service,
            port::Scope {
                namespace: "user".into(),
                id: "u1".into(),
            },
        )
        .with_organization("acme"),
    );
    let runtime = crate::fixtures::initial_runtime(&builder);
    let session = builder.create_session(&runtime).unwrap();
    let runner = builder.build_runner(&session, &runtime).await.unwrap();
    let info = builder.runtime_info(&runtime);
    crate::app::Controller::new(builder, true, session, runner, info)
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
    assert!(matches!(
        run("--scope organization --key baseline use tabs")(),
        Ok(Reply::MemoryServiceResult { .. })
    ));
    assert!(matches!(run("--scope team x")(), Ok(Reply::Usage(_))));
    let requests = service.requests.lock().unwrap();
    assert_eq!(requests.len(), 3);
    let organization = &requests[2];
    assert_eq!(organization.key.as_deref(), Some("baseline"));
    assert_eq!(
        organization.context.organization_id.as_deref(),
        Some("acme")
    );
    assert_eq!(organization.context.origin, port::Origin::Human);
    assert_eq!(
        organization.context.write_scope.as_ref().unwrap().namespace,
        "organization"
    );
    let user = &requests[0];
    assert_eq!(user.context.origin, port::Origin::Human);
    assert_eq!(
        user.context.write_scope,
        Some(user.context.scopes[0].clone())
    );
    assert_eq!(user.metadata["kind"], "fact");
    assert!(!user.metadata.contains_key("key"));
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
    use otto_core::session::local_command::LocalCommandStatus;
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
    use otto_core::session::local_command::LocalCommandStatus;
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
    use otto_core::session::Session;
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
