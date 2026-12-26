//! Builder tool sets: plugin hooks, built-in file tools and web tools.

use super::*;

impl Builder {
    pub fn plugin_runtime(
        &self,
        snapshot: &otto_plugin::Snapshot,
        secrets: &[String],
    ) -> Result<Arc<otto_plugin::hooks::Runtime>, String> {
        let mut package_environment = std::collections::BTreeMap::new();
        for installed in snapshot.packages.iter().filter(|p| p.trusted) {
            let bound = otto_plugin::runtime::package_environment(
                &self.config,
                &installed.name,
                &self.environment,
            )?;
            if !bound.is_empty() {
                package_environment.insert(installed.name.clone(), bound);
            }
        }
        otto_plugin::hooks::Runtime::new(
            snapshot,
            Path::new(&self.home),
            &self.config.hooks,
            otto_plugin::hooks::Execution {
                executor: self.command_executor.clone(),
                environment: self.sandbox_environment.clone().unwrap_or_default(),
                package_environment,
                workspace: self.workspace.root().into(),
                guard: otto_tool::project_guard::Guard::for_config(
                    &self.config,
                    &self.home,
                    &self.workspace_path,
                ),
                secrets: secrets.to_vec(),
                logger: self.logger.clone(),
            },
        )
    }

    pub(crate) fn builtin_file_tools(&self, max_output: usize) -> Vec<Box<dyn Tool + Send + Sync>> {
        vec![
            Box::new(read::ReadTool::new(Arc::clone(&self.workspace), max_output)),
            Box::new(write::WriteTool::new(Arc::clone(&self.workspace))),
            Box::new(edit::EditTool::new(Arc::clone(&self.workspace))),
        ]
    }

    /// The web tools: `web_fetch` and `web_search`; the search backend is
    /// chosen from the environment. `secrets` are values a URL or query may not contain.
    pub(crate) fn web_tools(
        &self,
        max_output: usize,
        secrets: &[String],
        runtime: Option<&Runtime>,
    ) -> Vec<Box<dyn Tool + Send + Sync>> {
        otto_web_tools::tools_with_network_mode(
            &self.web,
            max_output,
            self.web_network_mode(),
            secrets,
            &|name| self.environment.get(name).cloned(),
            self.hosted_search(runtime),
        )
    }

    fn web_network_mode(&self) -> otto_web_tools::NetworkMode {
        use otto_web_tools::NetworkMode;
        match self.planned_sandbox_info().network {
            SandboxNetwork::Denied => NetworkMode::Deny,
            SandboxNetwork::Filtered => NetworkMode::Filtered,
            SandboxNetwork::Allowed | SandboxNetwork::Unconfined => NetworkMode::Allow,
        }
    }

    fn web_network_denied(&self) -> bool {
        !matches!(self.web_network_mode(), otto_web_tools::NetworkMode::Allow)
    }

    /// Whether the model provider runs web searches itself: the `chatgpt`
    /// provider's hosted `web_search`, used when no Google or Brave key is
    /// configured and the sandbox allows unfiltered network access. The hosted search
    /// runs at OpenAI, outside Otto's host approvals.
    pub(crate) fn hosted_search(&self, runtime: Option<&Runtime>) -> bool {
        runtime.is_some_and(|runtime| runtime.provider_type == otto_config::PROVIDER_CHATGPT)
            && !self.web_network_denied()
            && otto_web_tools::search_is_keyless(&|name| self.environment.get(name).cloned())
    }
}

#[cfg(test)]
mod tests;
