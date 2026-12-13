//! Injection of a memory service in place of a plugin memory source, for
//! tests. Production memory comes only from `[memory] backend =
//! "plugin:<package>"`. This module is compiled under `cfg(test)` or the
//! `test-support` feature, never in a shipped build.
//!
//! An injected service gets the grant a plugin source gets: the user and
//! workspace scopes of the memory context, the
//! input classes `message`, `tool_result` and `explicit_memory`, and
//! background evolution. The client is built once, with the workspace scope
//! of the builder it was injected into, and is shared by every workspace of
//! the process, so a test that remembers or observes in a second workspace
//! needs a service injected there.

use std::path::Path;
use std::sync::Arc;

use otto_config::memory::MemoryRuntime;
use otto_config::resolve::Runtime;
use otto_core::memory::{LearningGrant, MemoryService, Origin, Scope};

use crate::runtime::builder::Builder;
use crate::runtime::wiring::{MemoryWiring, workspace_memory_scope};
use otto_extension::memory::client::Client;

/// A memory service and the host identity it runs under.
#[derive(Clone)]
pub struct MemoryInjection {
    service: Arc<dyn MemoryService>,
    user_scope: Scope,
}

impl MemoryInjection {
    /// A service the test supplies. The client owns it: closing the runtime
    /// closes the service once, as for a plugin source.
    pub fn new(service: Arc<dyn MemoryService>, user_scope: Scope) -> Self {
        Self {
            service,
            user_scope,
        }
    }

    /// The default fixture identity: user scope `user/fixture-user`.
    pub fn with_fixture_user(service: Arc<dyn MemoryService>) -> Self {
        Self::new(
            service,
            Scope {
                namespace: "user".into(),
                id: "fixture-user".into(),
            },
        )
    }

    fn validate(&self) -> Result<(), String> {
        self.user_scope
            .validate()
            .map_err(|error| error.to_string())
    }
}

/// Sets the memory identity of `builder` and builds the client. The workspace
/// scope of `builder` must be set first, since the grant covers it.
fn client(builder: &mut Builder, injection: &MemoryInjection) -> Result<Client, String> {
    injection.validate()?;
    let shared = builder.shared_mut();
    shared.memory.user_scope_override = Some(injection.user_scope.clone());
    let grant = LearningGrant {
        scopes: builder.memory_context(Origin::Human, None).scopes,
        input_classes: ["message", "tool_result", "explicit_memory"]
            .map(String::from)
            .to_vec(),
        background: true,
    };
    Client::new(injection.service.clone(), grant).map_err(|error| error.to_string())
}

/// Gives `builder` an injected memory service, with the workspace scope
/// already set on it, and the recall limits of a default configuration.
pub fn inject_memory(builder: &mut Builder, injection: &MemoryInjection) {
    let client = client(builder, injection).expect("memory client");
    builder.shared_mut().memory = MemoryWiring {
        client: Some(Arc::new(client)),
        usable: true,
        recall_limit: 8,
        recall_token_budget: 1000,
        ..builder.memory.clone()
    };
}

/// Gives `builder` an injected memory service as a host would, with the
/// workspace scope of `workspace`.
pub fn wire_memory_service(
    builder: &mut Builder,
    workspace: &Path,
    service: Arc<dyn MemoryService>,
) {
    builder.workspace_scope =
        workspace_memory_scope(&MemoryRuntime::default(), &workspace.to_string_lossy())
            .expect("workspace scope");
    inject_memory(builder, &MemoryInjection::with_fixture_user(service));
}

/// The startup counterpart of `startup::open_memory` for an injected
/// service. It runs after `open_memory`, which has set the workspace scope
/// and the recall limits. It does nothing when `[memory] enabled = false`
/// and applies the content guard and the `require_encryption` check of a
/// plugin source. A test that injects a service configures no plugin backend.
pub(crate) fn open_injected_memory(
    builder: &mut Builder,
    memory_config: &MemoryRuntime,
    runtime: &Runtime,
    injection: &MemoryInjection,
) -> Result<(), String> {
    if !memory_config.enabled {
        return Ok(());
    }
    let guard =
        otto_extension::memory::guard::content_guard(&builder.secret_values(Some(runtime)))?;
    let client = client(builder, injection)?
        .with_guard(Arc::new(guard))
        .map_err(|error| builder.redact_error(&error.to_string(), Some(runtime)))?;
    if memory_config.require_encryption && client.describe().encryption_at_rest != Some(true) {
        return Err("selected memory service does not guarantee encryption at rest".into());
    }
    let shared = builder.shared_mut();
    shared.memory.client = Some(Arc::new(client));
    shared.memory.usable = true;
    Ok(())
}
