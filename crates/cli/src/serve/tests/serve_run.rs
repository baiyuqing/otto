//! Startup and shutdown of [`run`] without a bound listener.

use super::*;
use crate::terminate::{Action, Terminate};
use otto_assembly::sandbox_runtime::{OpenOptions, open_sandbox_runtime};

/// Runs `serve::run` with neither a TCP address nor a socket path, so it
/// starts, finds nothing to serve, and shuts down.
async fn run_without_listeners(workspace_roots: Vec<String>) -> (i32, String, String, Terminate) {
    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
    let workspace_path = canonical_directory(workspace.path()).expect("canonical");
    let builder = otto_assembly::fixtures::builder(&workspace_path, sessions.path());
    let runtime = otto_assembly::fixtures::initial_runtime(&builder);
    // Opening with a cancelled token yields an unavailable runtime and starts
    // no process.
    let cancelled = CancellationToken::new();
    cancelled.cancel();
    let sandbox = open_sandbox_runtime(&OpenOptions::default(), &cancelled).await;
    let terminate = Terminate::new();
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let code = run(
        ServeOptions {
            builder,
            runtime,
            listen: ServerRuntime {
                workspace_roots,
                ..Default::default()
            },
            server_token: String::new(),
            control: SandboxSwitch::new(sandbox),
            reloader: None,
            delivery_setup_executor: None,
            delivery_setup_environment: None,
            terminate: &terminate,
        },
        &mut stdout,
        &mut stderr,
        &CancellationToken::new(),
    )
    .await;
    (
        code,
        String::from_utf8(stdout).expect("utf-8"),
        String::from_utf8(stderr).expect("utf-8"),
        terminate,
    )
}

#[tokio::test]
async fn run_without_a_listener_starts_and_exits_zero() {
    let (code, stdout, stderr, terminate) = run_without_listeners(Vec::new()).await;
    assert_eq!(code, 0, "{stderr}");
    assert_eq!(stdout, "");
    assert_eq!(stderr, "");
    assert_eq!(terminate.on_signal(false), Action::Cancel);
}

#[tokio::test]
async fn run_reports_a_missing_workspace_root_and_exits_one() {
    let directory = tempfile::tempdir().expect("directory");
    let missing = directory.path().join("missing");
    let (code, stdout, stderr, _) =
        run_without_listeners(vec![missing.to_string_lossy().into_owned()]).await;
    assert_eq!(code, 1);
    assert_eq!(stdout, "");
    assert!(stderr.starts_with("otto: "), "{stderr}");
    assert!(stderr.ends_with('\n'), "{stderr}");
}
