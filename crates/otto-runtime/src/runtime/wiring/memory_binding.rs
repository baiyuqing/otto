//! Builder memory context, memory tools and memory binding.

use super::*;

impl Builder {
    pub fn memory_context(
        &self,
        origin: otto_core::memory::Origin,
        session_id: Option<String>,
    ) -> otto_core::memory::MemoryContext {
        let user = self.memory.user_scope();
        let workspace = neutral_scope(&self.workspace_scope);
        let organization_id = self
            .memory
            .extension
            .as_ref()
            .and_then(|extension| extension.organization_id.clone());
        let mut scopes = vec![user.clone(), workspace.clone()];
        if let Some(id) = &organization_id {
            scopes.push(otto_core::memory::Scope {
                namespace: "organization".into(),
                id: id.clone(),
            });
        }
        otto_core::memory::MemoryContext {
            organization_id,
            principal: user.id.clone(),
            scopes,
            write_scope: Some(workspace.clone()),
            workspace_id: Some(workspace.id),
            session_id,
            task_id: None,
            origin,
        }
    }

    /// The memory tools of the selected plugin or extension source. Empty
    /// when no client is available.
    pub(crate) fn memory_tools(&self, max_output: usize) -> Vec<Box<dyn Tool + Send + Sync>> {
        self.memory
            .client
            .as_ref()
            .map(|client| {
                crate::tool::memory_service::tools(
                    client.clone(),
                    self.memory_context(otto_core::memory::Origin::Model, None),
                    max_output,
                )
            })
            .unwrap_or_default()
    }

    /// Whether memory tools belong in this build. The boundary half of the
    /// decision is checked by the caller that already knows it.
    pub(crate) fn memory_usable(&self) -> bool {
        self.memory.usable
    }
}

impl Builder {
    /// Binds the memory source of the runner for one session. `client` is the
    /// runner's client.
    pub(crate) fn bind_selected_memory(
        &self,
        session_id: String,
        client: Option<Arc<crate::memory::client::Client>>,
    ) -> Result<Option<Arc<dyn otto_core::agent::memory::MemoryRecall + Send + Sync>>, BuildError>
    {
        Ok(client.map(|client| {
            let observes = client.mode() == otto_core::memory::AuthorizationMode::DelegatedLearning
                && client
                    .describe()
                    .capability(otto_core::memory::Operation::Observe)
                    .is_ok_and(|capability| capability.supports_delegated_learning);
            Arc::new(ServiceBinding {
                client,
                observes,
                context: self.memory_context(otto_core::memory::Origin::Model, Some(session_id)),
                closed: AtomicBool::new(false),
            }) as Arc<dyn otto_core::agent::memory::MemoryRecall + Send + Sync>
        }))
    }

    /// The memory, skill and sub-agent halves of `boundaryToolDefinitions`. The
    /// caller splices them around the bash definition.
    pub(crate) fn boundary_memory_definitions(&self, max_output: usize) -> Vec<ToolDefinition> {
        if !self.memory.usable {
            return Vec::new();
        }
        // The plugin's capabilities are known only after it starts, so the
        // check sees every memory tool it could register.
        if self.memory.plugin.is_some() {
            use otto_core::memory::Operation;
            return [Operation::Recall, Operation::Remember, Operation::Forget]
                .into_iter()
                .map(crate::tool::memory_service::service_definition)
                .collect();
        }
        self.memory_tools(max_output)
            .iter()
            .map(|tool| tool.definition())
            .collect()
    }

    /// The skill and sub-agent definitions the boundary check must see.
    /// `dynamic` is the redaction-boundary gate on the sub-agent tools.
    pub(crate) fn boundary_catalog_definitions(
        &self,
        max_output: usize,
        dynamic: bool,
    ) -> Vec<ToolDefinition> {
        let mut definitions = Vec::new();
        if resolve_skills(&self.config, &self.environment, &self.workspace_path).enabled {
            definitions.push(SkillTool::new(skill::Catalog::default(), max_output).definition());
        }
        // Erring toward including the agent tools keeps the check
        // conservative; `build_catalogs` is the gate that surfaces the error.
        if dynamic
            && resolve_agents(&self.config, &self.environment, &self.workspace_path)
                .map(|agents| agents.enabled)
                .unwrap_or(true)
        {
            definitions.extend(subagent::tools::tool_definitions());
            definitions.extend(remind::definitions());
        }
        definitions
    }
}
