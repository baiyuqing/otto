use super::*;

#[tokio::test]
async fn routine_check_runs_directly_from_workspace() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = Workspace::new(dir.path()).unwrap();
    let executor = Arc::new(FakeExecutor::default());
    let tool = ProcessTool::new(bash(&workspace, executor.clone(), &[], 1024, &[]));
    let input = raw(r#"{"program":"make","args":["check"],"timeout_seconds":600}"#);
    let cancel = CancellationToken::new();
    assert!(
        tool.approval_spec_async(&input, &cancel)
            .await
            .unwrap()
            .is_none()
    );
    assert!(!tool.execute(&input, &cancel).await.is_error);
    let requests = executor.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].argv, strings(&["make", "check"]));
    assert_eq!(requests[0].dir, workspace.root());
}

#[tokio::test]
async fn ordinary_shell_and_direct_invocations_do_not_request_approval() {
    let (_dir, workspace) = temp_workspace();
    let executor = Arc::new(FakeExecutor::default());
    let elevated = Arc::new(FakeExecutor::default());
    let tool = ProcessTool::new(
        bash(&workspace, executor.clone(), &[], 1024, &[]).with_approvals(
            "session-1",
            Arc::new(BashApprovals::new(elevated.clone(), vec![])),
        ),
    );
    let cancel = CancellationToken::new();
    for (input, expected) in [
        (
            r#"{"program":"/bin/bash","args":["-c","printf hi | cat"]}"#,
            &["/bin/bash", "-c", "printf hi | cat"][..],
        ),
        (
            r#"{"program":"rg","args":["git push; rm -r"]}"#,
            &["rg", "git push; rm -r"][..],
        ),
    ] {
        let input = raw(input);
        assert!(
            tool.approval_spec_async(&input, &cancel)
                .await
                .unwrap()
                .is_none()
        );
        assert!(!tool.execute(&input, &cancel).await.is_error);
        assert_eq!(executor.requests().last().unwrap().argv, strings(expected));
    }
    assert_eq!(elevated.calls(), 0);
}

#[tokio::test]
async fn classified_direct_and_shell_calls_keep_the_effect_gate() {
    let (_dir, workspace) = temp_workspace();
    let executor = Arc::new(FakeExecutor::default());
    let tool = ProcessTool::new(
        bash(&workspace, executor.clone(), &[], 1024, &[]).with_approvals(
            "session-1",
            Arc::new(BashApprovals::new(executor.clone(), vec![])),
        ),
    );
    let cancel = CancellationToken::new();
    for (input, class) in [
        (r#"{"program":"git","args":["push"]}"#, "external_state"),
        (
            r#"{"program":"/bin/bash","args":["-o","pipefail","-lc","printf hi; rm -r fixture"]}"#,
            "destructive",
        ),
    ] {
        let input = raw(input);
        let spec = tool
            .approval_spec_async(&input, &cancel)
            .await
            .unwrap()
            .unwrap();
        let details: serde_json::Value = serde_json::from_str(&spec.details).unwrap();
        assert_eq!(details["effect"]["class"], class);
        let before = executor.calls();
        assert!(tool.execute(&input, &cancel).await.is_error);
        assert_eq!(executor.calls(), before);
    }
}

#[tokio::test]
async fn invalid_process_arguments_do_not_dispatch() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = Workspace::new(dir.path()).unwrap();
    let executor = Arc::new(FakeExecutor::default());
    let tool = ProcessTool::new(bash(&workspace, executor.clone(), &[], 1024, &[]));
    let cancel = CancellationToken::new();
    for input in [
        r#"{"command":"make check"}"#,
        r#"{"program":"make","args":["check"],"timeout_seconds":3601}"#,
    ] {
        let input = raw(input);
        assert!(tool.approval_spec_async(&input, &cancel).await.is_err());
        assert!(tool.execute(&input, &cancel).await.is_error);
    }
    assert_eq!(executor.calls(), 0);
}

#[tokio::test]
async fn a_return_stdout_argument_from_older_transcripts_is_ignored() {
    let (_dir, workspace) = temp_workspace();
    let executor = Arc::new(FakeExecutor::chunks(&["report\n"], &[]));
    let tool = ProcessTool::new(bash(&workspace, executor, &[], 1024, &[]));
    let schema = serde_json::to_string(&tool.definition()).unwrap();
    assert!(!schema.contains("return_stdout"), "{schema}");
    let input = raw(r#"{"program":"make","args":["report"],"return_stdout":true}"#);
    let result = tool.execute(&input, &CancellationToken::new()).await;
    assert!(!result.is_error, "{result:?}");
    assert!(
        result.content.starts_with("stdout:\nreport\n"),
        "{}",
        result.content
    );
}
