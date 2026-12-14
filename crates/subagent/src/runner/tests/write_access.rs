//! Write policies: resolved write and edit paths, and the Bash write scope.

use super::*;
use otto_sandbox::{
    CommandExecutor, Error, ExitStatus, Request, Streams, WritePattern, WriteScope,
};
use otto_workspace::confined::Workspace;

fn owned(patterns: &[&str]) -> WriteAccess {
    WriteAccess::Owned(
        patterns
            .iter()
            .map(|pattern| WritePattern::parse(pattern).expect("pattern"))
            .collect(),
    )
}

/// Child tools with a stub `write` over a real workspace at `root`.
fn owned_tools(root: &std::path::Path, patterns: &[&str]) -> ChildTools {
    let registry = Arc::new(Registry::new(vec![stub("write"), stub("edit")]).unwrap());
    let mut tools = child_tools(registry, owned(patterns), Arc::new(Inbox::new(None)));
    tools.workspace = Some(Arc::new(Workspace::new(root).expect("workspace")));
    tools
}

async fn write(tools: &ChildTools, path: &str) -> ToolExecution {
    let arguments = serde_json::json!({"path": path, "content": "x"}).to_string();
    execute_child(tools, "write", &arguments).await
}

#[tokio::test]
async fn owned_paths_match_the_resolved_path_not_the_argument_text() {
    let temp = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(temp.path()).unwrap();
    for directory in ["docs", "crates/controller/src", "outside-target"] {
        std::fs::create_dir_all(root.join(directory)).unwrap();
    }
    std::fs::write(root.join("crates/controller/src/lib.rs"), "x").unwrap();
    std::os::unix::fs::symlink(root.join("outside-target"), root.join("docs/link")).unwrap();
    let tools = owned_tools(&root, &["crates/controller/**", "docs/*.md"]);

    for allowed in [
        "crates/controller/src/lib.rs".to_string(),
        "docs/guide.md".to_string(),
        root.join("docs/absolute.md").display().to_string(),
        "docs/../crates/controller/src/lib.rs".to_string(),
    ] {
        let result = write(&tools, &allowed).await;
        assert!(!result.result.is_error, "{allowed}: {result:?}");
    }
    for denied in [
        "docs/../crates/core/src/lib.rs",
        "docs/a/b.md",
        "docs/link/escape.md",
        "crates/core/src/lib.rs",
        "../outside.md",
    ] {
        let result = write(&tools, denied).await;
        assert!(result.result.is_error, "{denied}: {result:?}");
        assert!(
            result
                .result
                .content
                .contains("write_policy owned_paths denies"),
            "{denied}: {result:?}"
        );
    }
    let outside = tempfile::tempdir().unwrap();
    let absolute_outside = outside.path().join("docs/x.md").display().to_string();
    assert!(write(&tools, &absolute_outside).await.result.is_error);
    std::os::unix::fs::symlink(outside.path(), root.join("docs/external")).unwrap();

    let any_depth = owned_tools(&root, &["docs/**"]);
    assert!(!write(&any_depth, "docs/sub/new.md").await.result.is_error);
    for denied in [
        "docs/../crates/controller/src/lib.rs",
        "docs/link/escape.md",
        "docs/external/x.md",
    ] {
        let result = write(&any_depth, denied).await;
        assert!(result.result.is_error, "{denied}: {result:?}");
    }
    let edit = execute_child(
        &tools,
        "edit",
        r#"{"path":"docs/../crates/core/src/lib.rs","old_string":"a","new_string":"b"}"#,
    )
    .await;
    assert!(edit.result.is_error, "{edit:?}");
}

#[tokio::test]
async fn owned_paths_without_a_workspace_deny_every_write() {
    let registry = Arc::new(Registry::new(vec![stub("write")]).unwrap());
    let tools = child_tools(registry, owned(&["**"]), Arc::new(Inbox::new(None)));
    let result = write(&tools, "anything.txt").await;
    assert!(result.result.is_error, "{result:?}");
}

#[test]
fn write_access_follows_the_definition_and_rejects_unusable_owned_paths() {
    let with = |policy: WritePolicy, paths: &[&str]| Definition {
        write_policy: policy,
        write_paths: paths.iter().map(|path| (*path).to_string()).collect(),
        ..definition("agent")
    };
    assert_eq!(
        WriteAccess::for_definition(None),
        Ok(WriteAccess::Workspace)
    );
    let cases = [
        (WritePolicy::SingleWriter, WriteScope::Workspace),
        (WritePolicy::ReadOnly, WriteScope::PrivateOnly),
        (WritePolicy::ProposeOnly, WriteScope::PrivateOnly),
    ];
    for (policy, scope) in cases {
        let access = WriteAccess::for_definition(Some(&with(policy, &[]))).unwrap();
        assert_eq!(access.command_scope(), scope, "{policy:?}");
    }
    let access = WriteAccess::for_definition(Some(&with(WritePolicy::OwnedPaths, &["docs/**"])));
    assert_eq!(
        access.unwrap().command_scope(),
        WriteScope::Paths(vec![WritePattern::parse("docs/**").unwrap()])
    );
    for paths in [&[][..], &["../escape/**"][..], &["/etc/**"][..]] {
        let definition = with(WritePolicy::OwnedPaths, paths);
        assert!(
            WriteAccess::for_definition(Some(&definition)).is_err(),
            "{paths:?} was accepted"
        );
    }
}

#[test]
fn a_registry_whose_bash_cannot_narrow_is_refused() {
    let registry = Arc::new(Registry::new(vec![stub("bash"), stub("read")]).unwrap());
    let error = WriteAccess::ReadOnly
        .registry(&registry)
        .err()
        .expect("a bash that cannot limit its writes is refused");
    assert!(error.contains("bash"), "{error}");
    let shared = WriteAccess::Workspace.registry(&registry).unwrap();
    assert!(Arc::ptr_eq(&shared, &registry));
}

/// Records each request and runs nothing.
#[derive(Default)]
struct RecordingExecutor {
    requests: Mutex<Vec<Request>>,
}

#[async_trait::async_trait]
impl CommandExecutor for RecordingExecutor {
    async fn execute(
        &self,
        request: Request,
        _streams: Streams<'_>,
        _cancel: &CancellationToken,
    ) -> (ExitStatus, Result<(), Error>) {
        self.requests.lock().unwrap().push(request);
        (ExitStatus::default(), Ok(()))
    }
}

/// Starts one child of a definition with `policy` that calls `bash` once and
/// returns the requests the executor saw and the child's tool definitions.
async fn run_bash_child(
    policy: WritePolicy,
    paths: &[&str],
) -> (Vec<Request>, Vec<otto_core::model::ToolDefinition>) {
    let temp = tempfile::tempdir().unwrap();
    let workspace = Arc::new(Workspace::new(temp.path()).unwrap());
    let executor = Arc::new(RecordingExecutor::default());
    let bash = otto_shell_tool::bash::BashTool::new(
        &workspace,
        executor.clone(),
        "/bin/sh",
        Vec::new(),
        std::time::Duration::from_secs(3),
        4096,
        &[],
    )
    .unwrap();
    let provider = FakeProvider::new();
    provider.add_route(
        match_any,
        vec![
            assistant_tool_call(
                "call-bash",
                "bash",
                r#"{"command":"touch created"}"#,
                Usage::default(),
            ),
            assistant_text("done", Usage::default()),
        ],
    );
    let tasks = Arc::new(Tasks::new());
    let mut config = test_config(&provider, &tasks, vec![Box::new(bash)]);
    config.workspace = Some(workspace);
    config.catalog = catalog(vec![Definition {
        name: "worker".into(),
        write_policy: policy,
        write_paths: paths.iter().map(|path| (*path).to_string()).collect(),
        ..Definition::default()
    }]);
    let (runner, _) = runner(config);
    runner
        .start(StartRequest {
            agent: "worker".into(),
            prompt: "run".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    wait_final(&tasks, "t1").await;
    let requests = executor.requests.lock().unwrap().clone();
    let tools = provider
        .requests()
        .first()
        .map(|request| request.tools.clone())
        .unwrap_or_default();
    (requests, tools)
}

fn bash_description(tools: &[otto_core::model::ToolDefinition]) -> String {
    tools
        .iter()
        .find(|tool| tool.name == "bash")
        .map(|tool| tool.description.clone())
        .expect("the child has bash")
}

#[tokio::test]
async fn the_child_bash_runs_within_the_scope_of_its_write_policy() {
    let docs = WriteScope::Paths(vec![WritePattern::parse("docs/**").unwrap()]);
    let cases = [
        (WritePolicy::ReadOnly, &[][..], WriteScope::PrivateOnly),
        (WritePolicy::ProposeOnly, &[][..], WriteScope::PrivateOnly),
        (WritePolicy::OwnedPaths, &["docs/**"][..], docs),
        (WritePolicy::SingleWriter, &[][..], WriteScope::Workspace),
    ];
    for (policy, paths, scope) in cases {
        let (requests, tools) = run_bash_child(policy, paths).await;
        assert_eq!(requests.len(), 1, "{policy:?}: {requests:?}");
        assert_eq!(requests[0].write_scope, scope, "{policy:?}");
        let description = bash_description(&tools);
        match scope {
            WriteScope::Workspace | WriteScope::WorkspaceAnd(_) => {
                assert!(!description.contains("write policy"))
            }
            WriteScope::PrivateOnly => {
                assert!(
                    description.contains("denies workspace writes"),
                    "{description}"
                )
            }
            WriteScope::Paths(_) => {
                assert!(
                    description.contains("paths matching docs/**"),
                    "{description}"
                )
            }
        }
    }
}
