//! The workspace context runs `git status` through the sandbox executor only
//! when the boundary is open and a bash tool holds the executor.

use super::*;
use otto_sandbox::{Error, ExitStatus, Streams};
use std::sync::atomic::{AtomicUsize, Ordering};

/// An executor that answers `git rev-parse` with branch `main` and
/// `git status --porcelain` with one modified file, and counts its calls.
#[derive(Default)]
struct GitExecutor {
    calls: AtomicUsize,
}

#[async_trait::async_trait]
impl CommandExecutor for GitExecutor {
    async fn execute(
        &self,
        request: otto_sandbox::Request,
        streams: Streams<'_>,
        _cancel: &CancellationToken,
    ) -> (ExitStatus, Result<(), Error>) {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let output = if request.argv.iter().any(|arg| arg == "rev-parse") {
            "main\n"
        } else {
            " M notes.txt\n"
        };
        let _ = streams.stdout.write_all(output.as_bytes());
        (ExitStatus::default(), Ok(()))
    }
}

fn builder_with_executor(root: &Path, bash_available: bool) -> (Builder, Arc<GitExecutor>) {
    let mut builder = builder(root);
    let executor = Arc::new(GitExecutor::default());
    builder.command_executor = Some(Arc::clone(&executor) as Arc<dyn CommandExecutor>);
    builder.sandbox_environment = Some(vec!["PATH=/usr/bin:/bin".into()]);
    builder.sandbox_info = SandboxInfo {
        bash_available,
        ..builder.sandbox_info.clone()
    };
    (builder, executor)
}

#[tokio::test]
async fn the_workspace_context_reports_git_status_when_bash_is_configured() {
    let dir = tempfile::tempdir().expect("temp dir");
    let (builder, executor) = builder_with_executor(dir.path(), true);
    let _guard = crate::fixtures::register_provider(builder.home.clone(), answering("unused"));
    let runtime = runtime(&builder);
    let session = session(&builder, "session-git");
    let runner = builder
        .build_runner(&session, &runtime)
        .await
        .expect("build runner");

    assert!(
        runner
            .system_prompt
            .contains("<git>git: main, 1 modified</git>"),
        "{}",
        runner.system_prompt
    );
    assert_eq!(executor.calls.load(Ordering::SeqCst), 2);
    runner.close();
    session.close_resources().await;
}

/// An executor with no bash tool to hold it is never used for the
/// workspace context.
#[tokio::test]
async fn the_workspace_context_does_not_use_an_executor_without_bash() {
    let dir = tempfile::tempdir().expect("temp dir");
    let (builder, executor) = builder_with_executor(dir.path(), false);
    let _guard = crate::fixtures::register_provider(builder.home.clone(), answering("unused"));
    let runtime = runtime(&builder);
    let session = session(&builder, "session-no-git");
    let runner = builder
        .build_runner(&session, &runtime)
        .await
        .expect("build runner");

    assert!(
        !runner.system_prompt.contains("<git>"),
        "{}",
        runner.system_prompt
    );
    assert_eq!(executor.calls.load(Ordering::SeqCst), 0);
    runner.close();
    session.close_resources().await;
}
