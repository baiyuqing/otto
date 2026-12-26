//! Exercise actual approval selection, application and the next Bash dispatch.
use super::*;
use otto_core::approval::{ApplicationState, ApprovalMode};
use otto_sandbox::{control::SandboxControl, network::NetworkPolicy};

const CONFIG: &str =
    "[sandbox]\nnetwork='filtered'\n[sandbox.network_policy]\nunknown_domain='ask'\n";
const CALL: &str = r#"{"command":"echo ok","sandbox_network_destination":"api.example:443","justification":"download dependencies"}"#;

struct Control {
    config: PathBuf,
    fail: bool,
    policy: Mutex<NetworkPolicy>,
}

#[async_trait::async_trait]
impl SandboxControl for Control {
    fn info(&self) -> SandboxInfo {
        SandboxInfo::default()
    }
    fn network_policy(&self) -> Option<NetworkPolicy> {
        Some(self.policy.lock().unwrap().clone())
    }
    async fn reload(&self) -> Result<SandboxInfo, String> {
        if self.fail {
            return Err("test reload refused".into());
        }
        let text = std::fs::read_to_string(&self.config).unwrap();
        let settings = otto_config::parse(&text).unwrap().sandbox.network_policy;
        self.policy.lock().unwrap().allowed_destinations = settings.allowed_destinations;
        Ok(self.info())
    }
}

fn fixture(
    workspace: &Workspace,
    config: PathBuf,
    fail: bool,
) -> (BashTool, Arc<FakeExecutor>, Arc<Control>) {
    std::fs::write(&config, CONFIG).unwrap();
    let executor = Arc::new(FakeExecutor::default());
    let control = Arc::new(Control {
        config: config.clone(),
        fail,
        policy: Mutex::new(NetworkPolicy {
            unknown_domain: "ask".into(),
            ..Default::default()
        }),
    });
    let tool = approving_tool(workspace, &executor)
        .with_grant_control(config, control.clone())
        .with_network_grants(Arc::default());
    (tool, executor, control)
}

async fn choose(tool: &BashTool, choice: &str) -> otto_core::approval::Request {
    let service = otto_approval::Service::in_memory().unwrap();
    let cancel = CancellationToken::new();
    let spec = tool
        .approval_spec_async(&raw(CALL), &cancel)
        .await
        .unwrap()
        .unwrap();
    let mut template = approval_request(&spec.version);
    template.subject.details = spec.details;
    service
        .set_mode(&template.scope, ApprovalMode::Manual)
        .unwrap();
    let request = service
        .create(otto_approval::Proposal {
            kind: template.kind,
            authority: spec.authority,
            scope: template.scope,
            subject: template.subject,
            title: spec.title,
            reason: spec.reason,
            persistent: spec.persistent,
            blocking: true,
            expires_at: None,
        })
        .unwrap();
    let actor = otto_approval::Actor::local("tui");
    let decided = service
        .decide_network(
            &request.id,
            &request.scope,
            request.revision,
            choice,
            &actor,
        )
        .unwrap();
    service
        .application(
            &request.id,
            &request.scope,
            ApplicationState::NotStarted,
            ApplicationState::Applying,
            "",
        )
        .unwrap();
    decided
}

#[tokio::test]
async fn session_choice_is_not_a_command_approval_or_a_config_edit() {
    let (dir, workspace) = temp_workspace();
    let (tool, executor, control) = fixture(&workspace, dir.path().join("config.toml"), false);
    let decision = choose(&tool, "network_session").await;
    let cancel = CancellationToken::new();
    tool.apply_approval(&raw(CALL), &cancel, &decision)
        .await
        .unwrap();
    assert_eq!(std::fs::read_to_string(&control.config).unwrap(), CONFIG);
    assert!(tool.approval_spec(&raw(CALL)).unwrap().is_none());
    assert!(
        tool.approval_spec(&raw(&CALL.replace("echo ok", "git push")))
            .unwrap()
            .is_some()
    );
    assert!(!run(&tool, "echo ok").await.is_error);
    assert_eq!(
        executor.requests()[0].session_destinations,
        ["api.example:443"]
    );
    let other = tool.clone().with_network_grants(Arc::default());
    assert!(other.approval_spec(&raw(CALL)).unwrap().is_some());
    control
        .policy
        .lock()
        .unwrap()
        .denied_domains
        .push("api.example".into());
    assert!(tool.approval_spec(&raw(CALL)).is_err());
    control.policy.lock().unwrap().denied_domains.clear();
    let grants = tool.network_grants.as_ref().unwrap();
    assert!(grants.revoke("api.example:443"));
    assert!(tool.approval_spec(&raw(CALL)).unwrap().is_some());
    grants.close();
    assert!(
        tool.apply_approval(&raw(CALL), &cancel, &decision)
            .await
            .is_err()
    );
    assert!(grants.list().is_empty());
}

#[tokio::test]
async fn always_choice_reloads_exact_grant_or_restores_configuration() {
    for fail in [false, true] {
        let (dir, workspace) = temp_workspace();
        let (tool, _, control) = fixture(&workspace, dir.path().join("config.toml"), fail);
        let decision = choose(&tool, "network_always").await;
        let applied = tool
            .apply_approval(&raw(CALL), &CancellationToken::new(), &decision)
            .await;
        assert_eq!(applied.is_err(), fail, "{applied:?}");
        let config = std::fs::read_to_string(&control.config).unwrap();
        if fail {
            assert_eq!(config, CONFIG);
        } else {
            let saved = otto_config::parse(&config).unwrap().sandbox.network_policy;
            assert_eq!(saved.allowed_destinations, ["api.example:443"]);
            assert!(tool.approval_spec(&raw(CALL)).unwrap().is_none());
            assert!(
                tool.approval_spec(&raw(&CALL.replace(":443", ":80")))
                    .unwrap()
                    .is_some()
            );
        }
        assert!(tool.network_grants.as_ref().unwrap().list().is_empty());
    }
}
