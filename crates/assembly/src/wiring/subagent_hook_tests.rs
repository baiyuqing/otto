//! The plugin hooks a sub-agent runs: `Builder::build_subagents` hands the
//! parent's hook runtime (`plugins`) and its session guard (`hook_guard`) to
//! each child through `OptionsTemplate`.

use super::subagent_template_tests::{Harness, wait};
use super::*;
use otto_core::model::Usage;
use otto_subagent::TaskStatus;
use otto_subagent::doubles::{assistant_text, match_any};
use otto_subagent::runner::StartRequest;
use std::time::Duration;

/// A trusted plugin `hooks` installed under `home` whose
/// `before_provider_call` hook appends `call` to `log`. Dropping it makes the
/// frozen package snapshot writable again so the temporary home can be
/// removed.
struct HookPlugin {
    log: PathBuf,
    snapshot: PathBuf,
}

impl HookPlugin {
    fn install(home: &Path) -> Self {
        let log = home.join("hook.log");
        let source = home.join("source-hooks");
        std::fs::create_dir_all(&source).expect("source");
        let body = format!("read input; echo call >> '{}'", log.display());
        let components = serde_json::json!({"version": 1, "hooks": {
            "before_provider_call": [{"command": ["/bin/sh", "-c", body]}]}});
        let manifest = serde_json::json!({
            "$schema": otto_plugin::package::PLUGIN_SCHEMA,
            "name": "hooks",
            "extensions": {"dev.otto": components}
        });
        std::fs::write(source.join("plugin.json"), manifest.to_string()).expect("manifest");
        let service = otto_plugin::Service::new(home);
        let installed = service
            .install(source.to_str().expect("utf-8 path"), None)
            .expect("install");
        service.change("hooks", "trust").expect("trust");
        Self {
            log,
            snapshot: service.package_path(&installed.digest),
        }
    }

    fn calls(&self) -> String {
        std::fs::read_to_string(&self.log).unwrap_or_default()
    }
}

impl Drop for HookPlugin {
    fn drop(&mut self) {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&self.snapshot, std::fs::Permissions::from_mode(0o755));
    }
}

/// Gives the harness builder a direct (unsandboxed) executor for hook
/// commands, then builds the hook runtime of the plugins under its home.
fn hook_runtime(harness: &mut Harness) -> Arc<otto_plugin::hooks::Runtime> {
    let root = harness.builder.workspace.root().to_path_buf();
    harness.builder.command_executor = Some(Arc::new(
        otto_sandbox::Executor::new(
            Arc::new(otto_sandbox::direct::DirectDriver::new()),
            otto_sandbox::Policy {
                filesystem: otto_sandbox::FilesystemMode::Unconfined,
                network: otto_sandbox::NetworkMode::Allow,
            },
            &root,
        )
        .expect("executor"),
    ));
    harness.builder.sandbox_environment = Some(vec!["PATH=/usr/bin:/bin".into()]);
    let plugins = otto_plugin::Snapshot::load(
        harness.root.path(),
        &harness.builder.config,
        &harness.builder.environment,
    );
    let extensions = harness
        .builder
        .plugin_runtime(&plugins, &[])
        .expect("hook runtime");
    assert!(extensions.has_hooks());
    extensions
}

async fn run_child(
    harness: &Harness,
    extensions: Arc<otto_plugin::hooks::Runtime>,
    hook_guard: Option<Arc<otto_plugin::hooks::SessionGuard>>,
) -> otto_subagent::Task {
    harness
        .provider
        .add_route(match_any, vec![assistant_text("done", Usage::default())]);
    let (runner, _tools, _resources) = harness.build_with(Vec::new(), Some(extensions), hook_guard);
    let runner = runner.expect("runner");
    let task = runner
        .start(StartRequest {
            prompt: "work".into(),
            ..StartRequest::default()
        })
        .await
        .expect("start");
    wait(&runner, &task, Duration::from_secs(20)).await
}

#[tokio::test]
async fn a_child_runs_the_parent_plugin_hooks() {
    let mut harness = Harness::new(true);
    let plugin = HookPlugin::install(harness.root.path());
    let extensions = hook_runtime(&mut harness);
    let task = run_child(&harness, extensions, None).await;
    assert_eq!(task.status, TaskStatus::Succeeded, "{}", task.error);
    assert_eq!(harness.provider.requests().len(), 1);
    assert_eq!(plugin.calls(), "call\n");
}

/// A guard whose session ownership has ended refuses every hook of a managed
/// session, so the child's hook does not run and its provider call is not
/// made.
#[tokio::test]
async fn a_child_hook_is_refused_by_the_parent_session_guard() {
    let mut harness = Harness::new(true);
    let plugin = HookPlugin::install(harness.root.path());
    let extensions = hook_runtime(&mut harness);
    let closed = CancellationToken::new();
    closed.cancel();
    let guard = otto_plugin::hooks::session_guard(
        Arc::new(|| None),
        PathBuf::from(&harness.builder.workspace_path),
        closed,
        true,
    );
    let task = run_child(&harness, extensions, Some(guard)).await;
    assert_eq!(task.status, TaskStatus::Failed);
    assert_eq!(task.error, "session ownership lost");
    assert_eq!(plugin.calls(), "");
    assert!(harness.provider.requests().is_empty());
}
