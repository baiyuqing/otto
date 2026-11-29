//! Tests for a Bash tool narrowed to a write scope.

use super::*;
use crate::sandbox::{WritePattern, direct::DirectDriver};

fn narrowed(tool: &BashTool, scope: &WriteScope) -> Box<dyn Tool + Send + Sync> {
    tool.with_write_scope(scope)
        .expect("bash always returns a narrowed copy")
}

fn docs() -> WriteScope {
    WriteScope::Paths(vec![WritePattern::parse("docs/**").expect("pattern")])
}

#[tokio::test]
async fn a_narrowed_copy_sends_its_scope_and_describes_it() {
    let (_dir, workspace) = temp_workspace();
    let executor = Arc::new(FakeExecutor::default());
    let tool = bash(&workspace, executor.clone(), &[], 1024, &[]);
    let base = tool.definition().description;
    assert!(!base.contains("write policy"), "{base}");

    for (scope, note) in [
        (WriteScope::PrivateOnly, "denies workspace writes"),
        (docs(), "limits workspace writes to paths matching docs/**"),
    ] {
        let copy = narrowed(&tool, &scope);
        let description = copy.definition().description;
        assert!(description.starts_with(&base), "{description}");
        assert!(description.contains(note), "{description}");
        let result = copy
            .execute(&raw(r#"{"command":"touch x"}"#), &CancellationToken::new())
            .await;
        assert!(!result.is_error, "{result:?}");
        assert_eq!(
            executor.requests().last().expect("request").write_scope,
            scope
        );
    }
    run(&tool, "touch x").await;
    assert_eq!(
        executor.requests().last().expect("request").write_scope,
        WriteScope::Workspace,
        "narrowing changed the original tool"
    );
}

#[tokio::test]
async fn a_driver_that_cannot_narrow_makes_bash_unavailable_for_the_agent() {
    let (dir, workspace) = temp_workspace();
    let executor: Arc<dyn CommandExecutor> = Arc::new(
        Executor::new(
            Arc::new(DirectDriver::new()),
            Policy {
                filesystem: FilesystemMode::Unconfined,
                network: NetworkMode::Allow,
            },
            workspace.root(),
        )
        .expect("unconfined executor"),
    );
    let tool = BashTool::new(
        &workspace,
        executor,
        "/bin/sh",
        strings(&["PATH=/usr/bin:/bin"]),
        Duration::from_secs(3),
        1024,
        &[],
        Arc::new(crate::tool::bash_output::Logs::for_session("test-session")),
    )
    .expect("tool");
    for scope in [WriteScope::PrivateOnly, docs()] {
        let result = narrowed(&tool, &scope)
            .execute(
                &raw(r#"{"command":"mkdir -p docs && touch docs/x created"}"#),
                &CancellationToken::new(),
            )
            .await;
        assert!(result.is_error, "{result:?}");
        assert_eq!(result.content, WRITE_SCOPE_UNENFORCEABLE);
        assert_eq!(
            outcome(&result).effect_certainty,
            otto_core::model::EffectCertainty::NotStarted
        );
    }
    assert!(!dir.path().join("created").exists());
    assert!(!dir.path().join("docs").exists());
}

#[tokio::test]
async fn a_narrowed_copy_refuses_unsandboxed_and_excluded_runs() {
    let (_dir, workspace) = temp_workspace();
    let confined = Arc::new(FakeExecutor::default());
    let elevated = Arc::new(FakeExecutor::default());
    let unconfined = Arc::new(FakeExecutor::default());
    let approvals = Arc::new(BashApprovals::new(elevated.clone(), Vec::new()));
    let tool = bash(&workspace, confined.clone(), &[], 1024, &[])
        .with_approvals("s1", approvals.clone())
        .with_excluded_commands(Arc::new(ExcludedCommands::new(
            unconfined.clone(),
            Vec::new(),
            strings(&["make *"]),
        )));
    let copy = narrowed(&tool, &WriteScope::PrivateOnly);
    let escalated = json!({
        "command": "touch x",
        "sandbox_permissions": "require_escalated",
        "justification": "needs the real home",
    })
    .to_string();
    let excluded = json!({"command": "make all"}).to_string();
    for arguments in [&escalated, &excluded] {
        let spec = copy.approval_spec(&raw(arguments));
        let Err(refused) = spec else {
            panic!("approval was offered for {arguments}");
        };
        assert_eq!(refused.content, UNSANDBOXED_UNAVAILABLE);
        let result = copy
            .execute(&raw(arguments), &CancellationToken::new())
            .await;
        assert!(result.is_error, "{result:?}");
        assert_eq!(result.content, UNSANDBOXED_UNAVAILABLE);
    }
    assert_eq!(approvals.pending_count("s1"), 0);
    assert_eq!(confined.calls() + elevated.calls() + unconfined.calls(), 0);

    let result = tool
        .execute(&raw(&excluded), &CancellationToken::new())
        .await;
    assert!(!result.is_error, "{result:?}");
    assert_eq!(
        unconfined.calls(),
        1,
        "the original tool lost its excluded list"
    );
}
