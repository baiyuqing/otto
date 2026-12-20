//! Unit tests of `fixtures::memory_injection`: what each entry point sets on
//! the builder, and the enable, identity and encryption checks of
//! `open_injected_memory`.

use std::path::Path;
use std::sync::Arc;

use otto_config::memory::MemoryRuntime;
use otto_core::memory::{
    Capability, Error, ErrorKind, MemoryService, Operation, RecallRequest, RecallResult, Scope,
    ServiceDescription,
};
use otto_core::operation::OperationControl;

use super::memory_injection::{
    MemoryInjection, inject_memory, open_injected_memory, wire_memory_service,
};
use crate::builder::Builder;
use crate::wiring::workspace_memory_scope;

/// A memory service that supports only recall and refuses every request.
struct FixtureMemory {
    encryption_at_rest: Option<bool>,
}

#[async_trait::async_trait]
impl MemoryService for FixtureMemory {
    fn describe(&self) -> ServiceDescription {
        ServiceDescription {
            capabilities: vec![Capability::new(Operation::Recall)],
            encryption_at_rest: self.encryption_at_rest,
            ..ServiceDescription::new("fixture-memory".into())
        }
    }

    async fn recall(
        &self,
        _request: &RecallRequest,
        _control: &dyn OperationControl,
    ) -> otto_core::memory::Result<RecallResult> {
        Err(Error::new(ErrorKind::Unsupported))
    }
}

fn service(encryption_at_rest: Option<bool>) -> Arc<dyn MemoryService> {
    Arc::new(FixtureMemory { encryption_at_rest })
}

fn fixture_user() -> Scope {
    Scope {
        namespace: "user".into(),
        id: "fixture-user".into(),
    }
}

fn workspace_scope(root: &Path) -> otto_memory::Scope {
    workspace_memory_scope(&MemoryRuntime::default(), &root.to_string_lossy())
        .expect("workspace scope")
}

/// A fixture builder whose workspace scope is set, as `startup::open_memory`
/// leaves it.
fn scoped_builder(root: &Path) -> Builder {
    let mut builder = super::builder(root, &root.join("sessions"));
    builder.workspace_scope = workspace_scope(root);
    builder
}

fn enabled(require_encryption: bool) -> MemoryRuntime {
    MemoryRuntime {
        enabled: true,
        require_encryption,
        ..MemoryRuntime::default()
    }
}

fn open(
    builder: &mut Builder,
    config: &MemoryRuntime,
    injection: &MemoryInjection,
) -> Result<(), String> {
    let runtime = super::initial_runtime(builder);
    open_injected_memory(builder, config, &runtime, injection)
}

#[test]
fn inject_memory_sets_the_client_and_the_default_recall_limits() {
    let root = tempfile::tempdir().unwrap();
    let mut builder = scoped_builder(root.path());

    inject_memory(
        &mut builder,
        &MemoryInjection::with_fixture_user(service(None)),
    );

    let memory = &builder.memory;
    let client = memory.client.as_ref().expect("memory client");
    assert_eq!(client.describe().identity, "fixture-memory");
    assert!(memory.usable);
    assert_eq!(memory.recall_limit, 8);
    assert_eq!(memory.recall_token_budget, 1000);
    assert_eq!(memory.user_scope_override, Some(fixture_user()));
    assert_eq!(memory.user_scope(), fixture_user());
}

#[test]
fn wire_memory_service_sets_the_workspace_scope_and_injects_the_service() {
    let root = tempfile::tempdir().unwrap();
    let mut builder = super::builder(root.path(), &root.path().join("sessions"));

    wire_memory_service(&mut builder, root.path(), service(None));

    assert_eq!(builder.workspace_scope, workspace_scope(root.path()));
    let memory = &builder.memory;
    assert_eq!(
        memory
            .client
            .as_ref()
            .expect("memory client")
            .describe()
            .identity,
        "fixture-memory"
    );
    assert!(memory.usable);
    assert_eq!(memory.recall_limit, 8);
    assert_eq!(memory.user_scope_override, Some(fixture_user()));
}

#[test]
fn disabled_memory_opens_nothing() {
    let root = tempfile::tempdir().unwrap();
    let mut builder = scoped_builder(root.path());
    let config = MemoryRuntime {
        enabled: false,
        ..MemoryRuntime::default()
    };

    assert_eq!(
        open(
            &mut builder,
            &config,
            &MemoryInjection::with_fixture_user(service(None))
        ),
        Ok(())
    );

    assert!(builder.memory.client.is_none());
    assert!(!builder.memory.usable);
    assert_eq!(builder.memory.user_scope_override, None);
}

#[test]
fn enabled_memory_without_an_encryption_requirement_opens_any_service() {
    for encryption_at_rest in [None, Some(false), Some(true)] {
        let root = tempfile::tempdir().unwrap();
        let mut builder = scoped_builder(root.path());

        assert_eq!(
            open(
                &mut builder,
                &enabled(false),
                &MemoryInjection::with_fixture_user(service(encryption_at_rest))
            ),
            Ok(()),
            "{encryption_at_rest:?}"
        );

        let client = builder.memory.client.as_ref().expect("memory client");
        assert_eq!(client.describe().encryption_at_rest, encryption_at_rest);
        assert!(builder.memory.usable);
        assert_eq!(builder.memory.user_scope_override, Some(fixture_user()));
    }
}

#[test]
fn required_encryption_opens_only_a_service_that_guarantees_it() {
    let root = tempfile::tempdir().unwrap();
    let mut builder = scoped_builder(root.path());
    assert_eq!(
        open(
            &mut builder,
            &enabled(true),
            &MemoryInjection::with_fixture_user(service(Some(true)))
        ),
        Ok(())
    );
    assert!(builder.memory.client.is_some());
    assert!(builder.memory.usable);

    for encryption_at_rest in [None, Some(false)] {
        let root = tempfile::tempdir().unwrap();
        let mut builder = scoped_builder(root.path());
        assert_eq!(
            open(
                &mut builder,
                &enabled(true),
                &MemoryInjection::with_fixture_user(service(encryption_at_rest))
            ),
            Err("selected memory service does not guarantee encryption at rest".into()),
            "{encryption_at_rest:?}"
        );
        assert!(builder.memory.client.is_none(), "{encryption_at_rest:?}");
        assert!(!builder.memory.usable, "{encryption_at_rest:?}");
    }
}

#[test]
fn an_invalid_user_scope_is_rejected_before_it_is_applied() {
    let root = tempfile::tempdir().unwrap();
    let mut builder = scoped_builder(root.path());
    let invalid = Scope {
        namespace: String::new(),
        id: "fixture-user".into(),
    };
    let expected = invalid.validate().expect_err("empty namespace").to_string();

    assert_eq!(
        open(
            &mut builder,
            &enabled(false),
            &MemoryInjection::new(service(None), invalid)
        ),
        Err(expected)
    );

    assert_eq!(builder.memory.user_scope_override, None);
    assert!(builder.memory.client.is_none());
}
