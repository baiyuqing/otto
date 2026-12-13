//! The per-runner memory client of a `plugin:<package>` memory source.

use super::*;

impl Builder {
    /// The memory client of one runner. A test-injected service
    /// shares the client opened at startup; a plugin source starts
    /// the package's memory command here, where the runner's plugin runtime
    /// exists. A failure is an error when the source is `required`, otherwise
    /// a warning and no memory.
    pub(crate) async fn runner_memory_client(
        &self,
        plugins: &otto_extension::plugin::Snapshot,
        extensions: &Arc<otto_extension::plugin::hooks::Runtime>,
        runtime: &Runtime,
        dynamic: bool,
        warnings: &mut (dyn Write + Send),
    ) -> Result<Option<Arc<otto_extension::memory::client::Client>>, BuildError> {
        let Some(selection) = &self.memory.plugin else {
            return Ok(self.memory.client.clone());
        };
        if !self.memory.usable || !dynamic {
            return Ok(None);
        }
        match self
            .plugin_memory_client(selection, plugins, extensions, runtime)
            .await
        {
            Ok(client) => Ok(Some(Arc::new(client))),
            Err(reason) => {
                let reason = self.redact_error(&reason, Some(runtime));
                if selection.required {
                    return Err(reason);
                }
                let _ = writeln!(warnings, "warning: {reason}; continuing without memory");
                Ok(None)
            }
        }
    }

    async fn plugin_memory_client(
        &self,
        selection: &PluginMemorySelection,
        plugins: &otto_extension::plugin::Snapshot,
        extensions: &Arc<otto_extension::plugin::hooks::Runtime>,
        runtime: &Runtime,
    ) -> Result<otto_extension::memory::client::Client, String> {
        let source = extensions
            .memory_source(plugins, &selection.package, &CancellationToken::new())
            .await?;
        let grant = otto_core::memory::LearningGrant {
            scopes: vec![
                self.memory.user_scope(),
                neutral_scope(&self.workspace_scope),
            ],
            input_classes: ["message", "tool_result", "explicit_memory"]
                .map(String::from)
                .to_vec(),
            background: true,
        };
        let guard =
            otto_extension::memory::guard::content_guard(&self.secret_values(Some(runtime)))?;
        let client = otto_extension::memory::client::Client::new(Arc::new(source), grant)
            .and_then(|client| client.with_guard(Arc::new(guard)))
            .map_err(|error| error.to_string())?;
        if selection.require_encryption && client.describe().encryption_at_rest != Some(true) {
            return Err("selected memory service does not guarantee encryption at rest".into());
        }
        Ok(client)
    }
}
