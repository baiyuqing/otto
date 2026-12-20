//! The builder's memory decisions: the usable flag, the memory tools of an
//! injected client, the session binding, the boundary definitions, the
//! per-runner client gate, and the encryption requirement of a plugin source.

use super::selected_memory_tests::RecallOnly;
use super::*;
use otto_core::memory as port;
use otto_core::operation::OperationControl;
use otto_plugin::plugin_package::Fixture;

const MISSING_PLUGIN: &str = "memory plugin \"absent\" is not installed or is disabled";

/// A fixture builder whose workspace scope is the one startup derives for
/// `root`, so a grant over its memory context is valid.
fn builder(root: &Path) -> Builder {
    let mut builder = crate::fixtures::builder(root, &root.join("sessions"));
    builder.workspace_scope =
        workspace_memory_scope(&MemoryRuntime::default(), &root.to_string_lossy())
            .expect("workspace scope");
    builder
}

/// A client over `service` whose grant covers the builder's memory context.
fn client_for(
    builder: &Builder,
    service: Arc<dyn port::MemoryService>,
) -> Arc<otto_memory::client::Client> {
    let grant = port::LearningGrant {
        scopes: builder.memory_context(port::Origin::Model, None).scopes,
        input_classes: ["message", "tool_result", "explicit_memory"]
            .map(String::from)
            .to_vec(),
        background: true,
    };
    Arc::new(otto_memory::client::Client::new(service, grant).unwrap())
}

/// A recall-only service that also accepts delegated-learning `observe`.
struct Observing;

#[async_trait::async_trait]
impl port::MemoryService for Observing {
    fn describe(&self) -> port::ServiceDescription {
        let mut description = port::ServiceDescription::new("observing-service".into());
        description
            .capabilities
            .push(port::Capability::new(port::Operation::Recall));
        let mut observe = port::Capability::new(port::Operation::Observe);
        observe.supports_delegated_learning = true;
        observe.effects = vec![port::Effect::ChangeMemory];
        description.capabilities.push(observe);
        description
    }
    async fn recall(
        &self,
        _: &port::RecallRequest,
        _: &dyn OperationControl,
    ) -> port::Result<port::RecallResult> {
        Err(port::Error::new(port::ErrorKind::Unsupported))
    }
}

fn plugin(required: bool, require_encryption: bool, package: &str) -> PluginMemorySelection {
    PluginMemorySelection {
        package: package.into(),
        required,
        require_encryption,
    }
}

fn names(definitions: &[ToolDefinition]) -> Vec<String> {
    definitions
        .iter()
        .map(|definition| definition.name.clone())
        .collect()
}

#[test]
fn memory_usable_reports_the_wiring_flag() {
    let root = tempfile::tempdir().unwrap();
    let mut builder = builder(root.path());
    builder.shared_mut().memory.usable = true;
    assert!(builder.memory_usable());
    builder.shared_mut().memory.usable = false;
    assert!(!builder.memory_usable());
}

#[test]
fn memory_tools_are_the_tools_of_the_injected_client() {
    let root = tempfile::tempdir().unwrap();
    let mut builder = builder(root.path());
    assert!(builder.memory_tools(4096).is_empty());
    let client = client_for(&builder, Arc::new(RecallOnly::default()));
    builder.shared_mut().memory.client = Some(client);
    let names: Vec<String> = builder
        .memory_tools(4096)
        .iter()
        .map(|tool| tool.definition().name)
        .collect();
    assert_eq!(names, ["memory_search"]);
}

#[tokio::test]
async fn bind_selected_memory_binds_a_client_and_reads_its_observe_capability() {
    let root = tempfile::tempdir().unwrap();
    let builder = builder(root.path());
    assert!(
        builder
            .bind_selected_memory("session-1".into(), None)
            .unwrap()
            .is_none()
    );

    let recall = client_for(&builder, Arc::new(RecallOnly::default()));
    let bound = builder
        .bind_selected_memory("session-1".into(), Some(recall))
        .unwrap()
        .expect("a binding");
    assert!(!bound.observes_turns());
    let result = bound
        .recall(
            &otto_agent::memory::RecallRequest {
                query: "context".into(),
                limit: 4,
                token_budget: 1000,
            },
            &CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(result.records.len(), 1);
    assert_eq!(result.records[0].text, "Useful context");

    let observing = client_for(&builder, Arc::new(Observing));
    let bound = builder
        .bind_selected_memory("session-1".into(), Some(observing))
        .unwrap()
        .expect("a binding");
    assert!(bound.observes_turns());
}

#[test]
fn boundary_memory_definitions_follow_the_usable_flag_and_the_source() {
    let root = tempfile::tempdir().unwrap();
    let mut builder = builder(root.path());
    builder.shared_mut().memory.plugin = Some(plugin(false, false, "vault"));
    builder.shared_mut().memory.usable = false;
    assert!(builder.boundary_memory_definitions(4096).is_empty());

    builder.shared_mut().memory.usable = true;
    let definitions = builder.boundary_memory_definitions(4096);
    assert_eq!(names(&definitions), ["memory_search", "remember", "forget"]);
    assert_eq!(
        definitions[1],
        otto_memory::tool::service_definition(port::Operation::Remember)
    );

    builder.shared_mut().memory.plugin = None;
    let client = client_for(&builder, Arc::new(RecallOnly::default()));
    builder.shared_mut().memory.client = Some(client);
    assert_eq!(
        names(&builder.boundary_memory_definitions(4096)),
        ["memory_search"]
    );
}

/// The hooks runtime and plugin snapshot of `builder`'s home.
fn plugin_runtime(builder: &Builder) -> (otto_plugin::Snapshot, Arc<otto_plugin::hooks::Runtime>) {
    let plugins = otto_plugin::Snapshot::load(
        Path::new(&builder.home),
        &builder.config,
        &builder.environment,
    );
    let extensions = builder
        .plugin_runtime(&plugins, &[])
        .expect("hooks runtime");
    (plugins, extensions)
}

async fn runner_client(
    builder: &Builder,
    dynamic: bool,
) -> (
    Result<Option<Arc<otto_memory::client::Client>>, BuildError>,
    String,
) {
    let (plugins, extensions) = plugin_runtime(builder);
    let runtime = crate::fixtures::initial_runtime(builder);
    let mut warnings = Vec::new();
    let result = builder
        .runner_memory_client(&plugins, &extensions, &runtime, dynamic, &mut warnings)
        .await;
    (result, String::from_utf8(warnings).unwrap())
}

#[tokio::test]
async fn without_a_plugin_source_the_runner_shares_the_injected_client() {
    let root = tempfile::tempdir().unwrap();
    let mut builder = builder(root.path());
    let client = client_for(&builder, Arc::new(RecallOnly::default()));
    builder.shared_mut().memory.client = Some(Arc::clone(&client));
    let (result, warnings) = runner_client(&builder, false).await;
    let shared = result.unwrap().expect("the injected client");
    assert!(Arc::ptr_eq(&shared, &client));
    assert_eq!(warnings, "");
}

/// A plugin source starts only when memory is usable and the redaction
/// boundary admits dynamic content. Every other combination returns no client
/// without starting it, so even a missing required package is no error.
#[tokio::test]
async fn a_plugin_source_starts_only_when_usable_and_dynamic() {
    let root = tempfile::tempdir().unwrap();
    let mut builder = builder(root.path());
    builder.shared_mut().memory.plugin = Some(plugin(true, false, "absent"));
    for (usable, dynamic) in [(false, true), (true, false), (false, false)] {
        builder.shared_mut().memory.usable = usable;
        let (result, warnings) = runner_client(&builder, dynamic).await;
        assert!(
            result.as_ref().is_ok_and(Option::is_none),
            "usable {usable} dynamic {dynamic}: {:?}",
            result.map(|client| client.is_some())
        );
        assert_eq!(warnings, "", "usable {usable} dynamic {dynamic}");
    }

    builder.shared_mut().memory.usable = true;
    let (result, warnings) = runner_client(&builder, true).await;
    assert_eq!(result.err(), Some(MISSING_PLUGIN.to_string()));
    assert_eq!(warnings, "");
}

#[tokio::test]
async fn an_optional_plugin_source_that_fails_is_a_warning() {
    let root = tempfile::tempdir().unwrap();
    let mut builder = builder(root.path());
    builder.shared_mut().memory.plugin = Some(plugin(false, false, "absent"));
    builder.shared_mut().memory.usable = true;
    let (result, warnings) = runner_client(&builder, true).await;
    assert!(result.unwrap().is_none());
    assert_eq!(
        warnings,
        format!("warning: {MISSING_PLUGIN}; continuing without memory\n")
    );
}

/// Installs and trusts memory package `vault` whose `describe` declares
/// `encryption_at_rest`, and points the builder's memory at it.
fn vault_builder(
    fixture: &Fixture,
    encryption_at_rest: Option<bool>,
    require_encryption: bool,
) -> Builder {
    let mut description = port::ServiceDescription::new("vault-service".into());
    description
        .capabilities
        .push(port::Capability::new(port::Operation::Recall));
    description.encryption_at_rest = encryption_at_rest;
    let reply = serde_json::json!({ "result": description }).to_string();
    let body = format!("read line; printf '%s' '{reply}'");
    let path = fixture.package_with_extension(
        "vault",
        serde_json::json!({"version":1,"memory":{"command":["/bin/sh","-c",body],"timeout":"5s"}}),
    );
    fixture.install(&path);
    fixture.service().change("vault", "trust").unwrap();

    let mut builder = builder(fixture.home.path());
    builder.shared_mut().environment.extend(fixture.env());
    let root = builder.workspace.root().to_path_buf();
    builder.command_executor = Some(Arc::new(
        otto_sandbox::Executor::new(
            Arc::new(otto_sandbox::direct::DirectDriver::new()),
            otto_sandbox::Policy {
                filesystem: otto_sandbox::FilesystemMode::Unconfined,
                network: otto_sandbox::NetworkMode::Allow,
            },
            &root,
        )
        .unwrap(),
    ));
    builder.sandbox_environment = Some(vec!["PATH=/usr/bin:/bin".into()]);
    builder.shared_mut().memory.plugin = Some(plugin(true, require_encryption, "vault"));
    builder.shared_mut().memory.usable = true;
    builder
}

#[tokio::test]
async fn an_encryption_requirement_needs_a_service_that_declares_encryption() {
    for (declared, required, accepted) in [
        (Some(true), true, true),
        (None, false, true),
        (Some(false), false, true),
        (None, true, false),
        (Some(false), true, false),
    ] {
        let fixture = Fixture::new();
        let builder = vault_builder(&fixture, declared, required);
        let (result, warnings) = runner_client(&builder, true).await;
        assert_eq!(warnings, "", "{declared:?} {required}");
        if accepted {
            let client = result
                .unwrap_or_else(|error| panic!("{declared:?} {required}: {error}"))
                .expect("a plugin client");
            assert_eq!(client.describe().identity, "vault-service");
            assert_eq!(client.describe().encryption_at_rest, declared);
        } else {
            assert_eq!(
                result.err(),
                Some("selected memory service does not guarantee encryption at rest".to_string()),
                "{declared:?} {required}"
            );
        }
    }
}
