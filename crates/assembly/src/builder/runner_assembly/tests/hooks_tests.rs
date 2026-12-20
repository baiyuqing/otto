//! The `session_start` hook a build runs and the `session_end` hook it runs
//! itself only when the session closed while `session_start` was running.

use super::*;
use otto_sandbox::direct::DirectDriver;
use otto_sandbox::{Executor, FilesystemMode, NetworkMode, Policy};
use std::sync::atomic::Ordering;

fn hook(script: &str) -> otto_config::plugins::Hook {
    otto_config::plugins::Hook {
        command: vec!["/bin/sh".into(), "-c".into(), script.into()],
        timeout: "10s".into(),
        matcher: Vec::new(),
        lua: None,
    }
}

/// A builder that runs hooks with a direct executor in its workspace, with
/// the given `session_start` script and a `session_end` script that creates
/// the file `ended`.
fn hooked_builder(root: &Path, start: &str) -> Builder {
    let mut builder = builder(root);
    let workspace = builder.workspace.root().to_path_buf();
    builder.command_executor = Some(Arc::new(
        Executor::new(
            Arc::new(DirectDriver::new()),
            Policy {
                filesystem: FilesystemMode::Unconfined,
                network: NetworkMode::Allow,
            },
            &workspace,
        )
        .expect("executor"),
    ));
    builder.sandbox_environment = Some(vec!["PATH=/usr/bin:/bin".into()]);
    let hooks = &mut builder.shared_mut().config.hooks;
    hooks.session_start.push(hook(start));
    hooks.session_end.push(hook("read input; touch ended"));
    builder
}

/// A build whose `session_start` hook finishes while the session is open
/// leaves `session_end` to the session owner.
#[tokio::test]
async fn a_completed_start_hook_does_not_end_an_open_session() {
    let dir = tempfile::tempdir().expect("temp dir");
    let builder = hooked_builder(dir.path(), "read input; touch started");
    let root = builder.workspace.root().to_path_buf();
    let _guard = crate::fixtures::register_provider(builder.home.clone(), answering("unused"));
    let runtime = runtime(&builder);
    let session = session(&builder, "session-hooks-open");
    let runner = builder
        .build_runner(&session, &runtime)
        .await
        .expect("build runner");

    assert!(root.join("started").exists());
    let state = session.hooks();
    assert!(state.start.get().is_some_and(Result::is_ok));
    assert!(!state.end_requested.load(Ordering::SeqCst));
    assert!(!state.ended.load(Ordering::SeqCst));
    assert!(!state.end_done.is_cancelled());
    runner.close();
    session.close_resources().await;
}

/// When the session closes while `session_start` runs, the start task runs
/// `session_end` once and marks the end requested, run and done.
#[tokio::test]
async fn a_session_closed_during_the_start_hook_is_ended_by_the_start_task() {
    let dir = tempfile::tempdir().expect("temp dir");
    let builder = hooked_builder(
        dir.path(),
        "read input; touch started; sleep 20; touch should-not-finish",
    );
    let root = builder.workspace.root().to_path_buf();
    let _guard = crate::fixtures::register_provider(builder.home.clone(), answering("unused"));
    let runtime = runtime(&builder);
    let session = session(&builder, "session-hooks-closed");
    {
        let build = builder.build_runner(&session, &runtime);
        tokio::pin!(build);
        let started = async {
            while !root.join("started").exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        tokio::select! {
            result = &mut build => panic!("the build returned before the hook: {}", result.is_ok()),
            waited = tokio::time::timeout(Duration::from_secs(5), started) => {
                waited.expect("the start hook runs");
            }
        }
    }
    session.close().expect("close");

    let state = session.hooks();
    tokio::time::timeout(Duration::from_secs(5), state.end_done.cancelled())
        .await
        .expect("the start task ends the session");
    assert!(state.end_requested.load(Ordering::SeqCst));
    assert!(state.ended.load(Ordering::SeqCst));
    assert!(state.start.get().is_some_and(Result::is_err));
    assert!(!root.join("should-not-finish").exists());
}
