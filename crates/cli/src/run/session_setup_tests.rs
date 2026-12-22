//! Tests for the lease wait notice written before the initial session open.
//!
//! A real wait lasts at least 14 s (`MINIMUM_LEASE_SECONDS` = 12), so these
//! tests open through `prepare_listed` with a session path outside the
//! expected workspace directory. That open fails in path validation, before
//! it acquires the lease, while the notice query reads the real lease
//! directory of the same path. The wait itself is covered by the lease tests
//! in `otto-assembly`.

use super::*;
use otto_session::lease::{Lease, create_lease_dir};

#[tokio::test]
async fn startup_keeps_a_transient_session_in_memory_but_initializes_a_dynamic_session() {
    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let builder = otto_assembly::fixtures::builder(workspace.path(), sessions.path());
    let runtime = otto_assembly::fixtures::initial_runtime(&builder);

    let (session, warnings) = activate_initial_session(&builder, None, false, &runtime)
        .await
        .unwrap();
    assert!(session.path().is_empty());
    assert_eq!(session.header().version, CURRENT_VERSION);
    assert!(warnings.is_empty());

    let (session, warnings) = activate_initial_session(&builder, None, true, &runtime)
        .await
        .unwrap();
    let header = session.header();
    assert!(!header.id.is_empty());
    assert_eq!(header.model, runtime.model);
    // The durable session is lazy: no transcript file exists before the first append.
    assert!(session.path().is_empty());
    assert_eq!(header.workspace, workspace.path().to_string_lossy());
    assert!(warnings.is_empty());
}

#[test]
fn session_setup_forwards_explicit_runtime_overrides() {
    let options = CliOptions {
        provider: "example".into(),
        base_url: "https://example.invalid/v1".into(),
        model: "example/test-model".into(),
        thinking: "high".into(),
        shell_timeout: std::time::Duration::from_secs(7),
        max_output_bytes: 2048,
        ..CliOptions::default()
    };
    let overrides = overrides_from(&options);
    assert_eq!(overrides.provider, "example");
    assert_eq!(overrides.base_url, "https://example.invalid/v1");
    assert_eq!(overrides.model, "example/test-model");
    assert_eq!(overrides.thinking, "high");
    assert_eq!(overrides.shell_timeout, std::time::Duration::from_secs(7));
    assert_eq!(overrides.max_output_bytes, 2048);
}

/// A session path with a lease held by this process, renewed by its keeper.
fn held_session(dir: &Path, lease_seconds: u64) -> (PathBuf, Arc<Lease>) {
    let path = dir.join("s.jsonl");
    create_lease_dir(&path, lease_seconds).unwrap();
    let (lease, _) = Lease::acquire(&path).unwrap();
    (path, lease)
}

fn open_listed(path: &Path, workspace: &Path) -> (String, std::time::Duration) {
    let storage = otto_assembly::storage::Storage::default();
    let mut stderr = Vec::new();
    let started = Instant::now();
    let result = prepare_session_backend(
        storage.sessions(),
        Path::new("/nonexistent-session-root"),
        &workspace.to_string_lossy(),
        &path.to_string_lossy(),
        Some(12),
        true,
        &mut stderr,
    );
    let error = result.err().expect("the path is outside the session root");
    assert!(error.contains("outside the expected workspace"), "{error}");
    (String::from_utf8(stderr).unwrap(), started.elapsed())
}

#[test]
fn a_session_with_a_live_holder_gets_the_notice_before_the_open() {
    let tmp = tempfile::tempdir().unwrap();
    let (path, lease) = held_session(tmp.path(), 12);
    let (stderr, elapsed) = open_listed(&path, tmp.path());
    let heartbeat =
        std::fs::read_to_string(path.with_extension("lease").join("heartbeat")).unwrap();
    let heartbeat: serde_json::Value =
        serde_json::from_str(heartbeat.trim_end_matches('\0').trim()).unwrap();
    let host = heartbeat["host"].as_str().unwrap();
    assert_eq!(
        stderr,
        format!(
            "waiting up to 14 s for the session lease held by host {host} pid {}\n",
            std::process::id()
        )
    );
    assert!(elapsed.as_secs() < 10, "the open did not wait: {elapsed:?}");
    lease.release().unwrap();
}

#[test]
fn a_released_lease_gets_no_notice() {
    let tmp = tempfile::tempdir().unwrap();
    let (path, lease) = held_session(tmp.path(), 12);
    lease.release().unwrap();
    let (stderr, _) = open_listed(&path, tmp.path());
    assert_eq!(stderr, "");
}

#[test]
fn a_session_without_a_lease_gets_no_notice() {
    let tmp = tempfile::tempdir().unwrap();
    let (stderr, _) = open_listed(&tmp.path().join("s.jsonl"), tmp.path());
    assert_eq!(stderr, "");
}

/// The MCP runner swap waits for an active prompt, then installs a runner
/// built after it.
#[tokio::test]
async fn the_mcp_runner_swap_is_retried_until_the_active_prompt_ends() {
    use otto_subagent::doubles::{FakeProvider, assistant_text, match_any};
    use std::time::Duration;

    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let builder = otto_assembly::fixtures::builder(workspace.path(), sessions.path());
    let provider = FakeProvider::new();
    provider.add_route(match_any, vec![assistant_text("done", Default::default())]);
    let release = CancellationToken::new();
    provider.set_hook({
        let release = release.clone();
        Arc::new(move |_, _| {
            let release = release.clone();
            Box::pin(async move { release.cancelled().await })
        })
    });
    let _guard = otto_assembly::fixtures::register_provider(builder.home.clone(), provider.clone());
    let runtime = otto_assembly::fixtures::initial_runtime(&builder);
    let (session, _) = activate_initial_session(&builder, None, true, &runtime)
        .await
        .unwrap();
    let runner = builder.build_runner(&session, &runtime).await.unwrap();
    let info = builder.runtime_info(&runtime);
    let controller = Arc::new(Controller::new(builder, true, session, runner, info));

    let prompt = tokio::spawn({
        let controller = Arc::clone(&controller);
        async move {
            controller
                .prompt("hello", &mut |_| {}, &CancellationToken::new())
                .await
        }
    });
    while provider.requests().is_empty() {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let mut swapped = runtime.clone();
    swapped.thinking = "high".into();
    assert_ne!(controller.info().thinking, "high");
    let swap = spawn_mcp_runner_swap(Arc::clone(&controller), swapped, CancellationToken::new());
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!swap.is_finished());

    release.cancel();
    prompt.await.unwrap().unwrap();
    tokio::time::timeout(Duration::from_secs(10), swap)
        .await
        .expect("the swap ends after the prompt")
        .unwrap();
    assert_eq!(controller.info().thinking, "high");
}
