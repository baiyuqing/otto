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
    assert_eq!(requests[0].argv, strings(&["/usr/bin/make", "check"]));
    assert_eq!(requests[0].dir, workspace.root());
}

#[tokio::test]
async fn shell_and_unknown_invocations_cannot_dispatch_without_approval() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = Workspace::new(dir.path()).unwrap();
    let executor = Arc::new(FakeExecutor::default());
    let tool = ProcessTool::new(bash(&workspace, executor.clone(), &[], 1024, &[]));
    let cancel = CancellationToken::new();
    for input in [
        r#"{"program":"/bin/bash","args":["-c","printf hi"]}"#,
        r#"{"program":"./wrapper","args":["printf hi"]}"#,
        r#"{"program":"make","args":["check","--eval=anything"]}"#,
        r#"{"command":"make check"}"#,
        r#"{"program":"make","args":["check"],"timeout_seconds":3601}"#,
    ] {
        let input = raw(input);
        assert!(tool.approval_spec_async(&input, &cancel).await.is_err());
        assert!(tool.execute(&input, &cancel).await.is_error);
    }
    assert_eq!(executor.calls(), 0);
}
