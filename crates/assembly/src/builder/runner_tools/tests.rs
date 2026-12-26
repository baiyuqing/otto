//! Builder tool sets: whether the `chatgpt` provider's hosted web search is
//! used, which follows the planned `[sandbox].network` and the configured
//! search keys, and the bound environment a trusted package's hooks get.

use super::*;
use otto_sandbox::direct::DirectDriver;
use otto_sandbox::{Executor, FilesystemMode, NetworkMode, Policy};

fn builder_with_network(root: &Path, network: SandboxNetwork) -> Builder {
    let mut builder = crate::fixtures::builder(root, &root.join("sessions"));
    builder.sandbox_info = SandboxInfo {
        network,
        ..builder.sandbox_info.clone()
    };
    builder
}

fn runtime_of(provider_type: &str) -> Runtime {
    Runtime {
        provider_type: provider_type.into(),
        model: "gpt-test".into(),
        ..Runtime::default()
    }
}

#[test]
fn denied_and_filtered_planned_networks_block_web_access() {
    let dir = tempfile::tempdir().expect("temp dir");
    for (network, denied) in [
        (SandboxNetwork::Denied, true),
        (SandboxNetwork::Filtered, true),
        (SandboxNetwork::Unconfined, false),
        (SandboxNetwork::Allowed, false),
    ] {
        let builder = builder_with_network(dir.path(), network);
        assert_eq!(builder.web_network_denied(), denied, "{network:?}");
    }
}

#[test]
fn chatgpt_uses_hosted_search_when_the_network_is_open_and_no_search_key_is_set() {
    let dir = tempfile::tempdir().expect("temp dir");
    let builder = builder_with_network(dir.path(), SandboxNetwork::Unconfined);
    assert!(builder.hosted_search(Some(&runtime_of(otto_config::PROVIDER_CHATGPT))));
    assert!(!builder.hosted_search(Some(&runtime_of("openai-compatible"))));
    assert!(!builder.hosted_search(None));
}

#[test]
fn chatgpt_does_not_use_hosted_search_when_the_network_is_denied_or_filtered() {
    let dir = tempfile::tempdir().expect("temp dir");
    for network in [SandboxNetwork::Denied, SandboxNetwork::Filtered] {
        let builder = builder_with_network(dir.path(), network);
        assert!(!builder.hosted_search(Some(&runtime_of(otto_config::PROVIDER_CHATGPT))));
    }
}

#[test]
fn chatgpt_does_not_use_hosted_search_when_a_brave_key_is_configured() {
    let dir = tempfile::tempdir().expect("temp dir");
    let mut builder = builder_with_network(dir.path(), SandboxNetwork::Unconfined);
    builder
        .shared_mut()
        .environment
        .insert("BRAVE_API_KEY".into(), "fixture-brave-key".into());
    assert!(!builder.hosted_search(Some(&runtime_of(otto_config::PROVIDER_CHATGPT))));
}

/// Installs and trusts package `demo`, whose `session_start` hook writes the
/// value of `BOUND_NAME` to `bound.txt` in the workspace. Returns the plugin
/// service and the installed digest, for the permission reset at test end.
fn install_bound_package(home: &Path) -> (otto_plugin::Service, String) {
    let package = home.join("source-demo");
    std::fs::create_dir_all(&package).expect("package directory");
    let components = serde_json::json!({"version": 1,
        "hooks": {"session_start": [{"command": ["/bin/sh", "-c",
            "read input; printf '%s' \"$BOUND_NAME\" > bound.txt"]}]}});
    std::fs::write(
        package.join("plugin.json"),
        serde_json::json!({
            "$schema": otto_plugin::package::PLUGIN_SCHEMA,
            "name": "demo",
            "extensions": {"dev.otto": components},
        })
        .to_string(),
    )
    .expect("plugin manifest");
    let service = otto_plugin::Service::new(home);
    let installed = service
        .install(package.to_str().expect("UTF-8 path"), None)
        .expect("install");
    service.change("demo", "trust").expect("trust");
    (service, installed.digest)
}

/// A trusted package's hooks receive the variables its `[plugins.bindings]`
/// entry binds, resolved from the process environment.
#[tokio::test]
async fn a_trusted_package_hook_receives_its_bound_environment() {
    let home = tempfile::tempdir().expect("home");
    let (service, digest) = install_bound_package(home.path());
    let mut builder = crate::fixtures::builder(home.path(), &home.path().join("sessions"));
    let root = builder.workspace.root().to_path_buf();
    builder.command_executor = Some(Arc::new(
        Executor::new(
            Arc::new(DirectDriver::new()),
            Policy {
                filesystem: FilesystemMode::Unconfined,
                network: NetworkMode::Allow,
            },
            &root,
        )
        .expect("executor"),
    ));
    builder.sandbox_environment = Some(vec!["PATH=/usr/bin:/bin".into()]);
    let shared = builder.shared_mut();
    shared
        .environment
        .insert("PACKAGE_BOUND_VAR".into(), "test-bound-value".into());
    shared.config.plugins.bindings.insert(
        "demo".into(),
        otto_config::PluginBindings {
            env: Some(std::collections::BTreeMap::from([(
                "BOUND_NAME".to_string(),
                "${PACKAGE_BOUND_VAR}".to_string(),
            )])),
            ..Default::default()
        },
    );
    let _provider = crate::fixtures::register_provider(
        builder.home.clone(),
        Arc::new(UnusedProvider) as Arc<dyn Provider + Send + Sync>,
    );
    let session = SharedSession::memory(Header {
        id: "session-bound".into(),
        ..Header::default()
    });
    let runtime = crate::fixtures::initial_runtime(&builder);
    let runner = builder
        .build_runner(&session, &runtime)
        .await
        .expect("build runner");

    assert_eq!(
        std::fs::read_to_string(root.join("bound.txt")).expect("hook output"),
        "test-bound-value"
    );
    runner.close();
    session.close_resources().await;
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(
        service.package_path(&digest),
        std::fs::Permissions::from_mode(0o755),
    )
    .expect("restore permissions");
}

/// A provider the build needs but the hook test never calls.
struct UnusedProvider;

#[async_trait::async_trait]
impl Provider for UnusedProvider {
    async fn complete(
        &self,
        _request: &Request,
        _emit: StreamSink<'_>,
        _control: &dyn OperationControl,
    ) -> ProviderSettlement {
        unreachable!("the hook test sends no turn")
    }
}
