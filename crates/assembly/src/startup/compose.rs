//! Builder composition and initial runtime selection.

use super::*;

pub struct ComposeOptions {
    pub sandbox_driver_override: Option<String>,
    pub no_session: bool,
    /// Write passphrase-encrypted transcripts; see
    /// [`Builder::use_passphrase_transcripts`].
    pub passphrase_transcripts: bool,
    /// `otto --prompt`: every turn is unattended.
    pub headless: bool,
    pub overrides: Overrides,
    pub explicit_config: bool,
    pub logger: Arc<otto_log::Logger>,
}

pub struct Composed {
    pub builder: Builder,
    pub sandbox_settings: SandboxSettings,
}

/// Resolves the shell and the sandbox settings, opens MCP configuration, the
/// usage, task, schedule stores and the approval
/// service, then builds `Shared` and the workspace `Builder`. Warnings go to
/// `stderr` as each store fails to open; errors are already redacted.
#[allow(clippy::too_many_arguments)]
pub fn compose(
    options: ComposeOptions,
    loaded: &Loaded,
    configured: &Configured,
    host_entries: &[Vec<u8>],
    lookup: &EnvironmentLookup,
    storage: &Arc<crate::storage::Storage>,
    prepared: &PreparedWorkspace,
    workspace_path: &str,
    stderr: &mut (dyn Write + Send),
) -> Result<Composed, String> {
    let startup = &loaded.boundary;
    let config_file = &loaded.config;
    let environment = &configured.environment;
    let home = &loaded.home;
    if options
        .logger
        .enable_diagnostics(Path::new(home), crate::VERSION)
        .is_err()
    {
        let _ = writeln!(stderr, "warning: diagnostic file logging unavailable");
    }

    let mut shell = lookup.get("SHELL").cloned().unwrap_or_default();
    if shell.is_empty() {
        shell = "/bin/sh".to_string();
    }
    if let Ok(canonical) = canonical_executable_file(Path::new(&shell)) {
        shell = canonical.to_string_lossy().into_owned();
    }

    let sandbox_driver_override = options.sandbox_driver_override;
    let sandbox_settings =
        match resolve_sandbox_settings(config_file, sandbox_driver_override.as_deref()) {
            Ok(settings) => settings,
            Err(message) => return Err(startup.redact(&message)),
        };
    let mcp_config = match resolve_mcp(config_file, environment, workspace_path) {
        Ok(config) => config,
        Err(error) => return Err(error.to_string()),
    };
    let usage = match storage.usage(&Path::new(home).join(".otto/usage.db")) {
        Ok(store) => Some(store),
        Err(_) => {
            let _ = writeln!(
                stderr,
                "warning: usage store unavailable, continuing without usage history"
            );
            None
        }
    };
    let task_recorder = match storage.tasks(&Path::new(home).join(".otto/tasks.db")) {
        Ok(store) => Some(store),
        Err(_) => {
            let _ = writeln!(
                stderr,
                "warning: task history store unavailable, continuing without task recording"
            );
            None
        }
    };
    let schedule = open_schedule(storage, home, &mut *stderr);
    let workflow = super::environment::open_workflow(storage, home, &mut *stderr);
    let approvals = match storage
        .approvals(&Path::new(home).join(".otto/approvals.db"))
        .and_then(otto_approval::Service::from_store)
    {
        Ok(service) => Arc::new(service),
        Err(error) => return Err(error.to_string()),
    };
    approvals.start();
    let captured_auth = &configured.auth;
    let shared = Arc::new(Shared {
        storage: Arc::clone(storage),
        approvals,
        config_path: PathBuf::from(&loaded.config_path),
        config: config_file.clone(),
        environment: environment.clone(),
        home: home.clone(),
        session_root: prepared.session_root.clone(),
        shell: shell.clone(),
        no_session: options.no_session,
        headless: options.headless,
        overrides: options.overrides,
        host_entries: host_entries.to_vec(),
        sandbox_secrets_baseline: startup.sandbox_secrets.clone(),
        sandbox_secrets_baseline_complete: startup.complete,
        sandbox_driver_override: sandbox_driver_override.clone(),
        explicit_config: options.explicit_config,
        auth_path: captured_auth.path.clone(),
        auth_credentials: captured_auth.credentials.clone(),
        auth_credentials_loaded: captured_auth.loaded,
        usage,
        task_recorder,
        schedule,
        workflow,
        workflow_wake: Arc::default(),
        memory: super::super::wiring::MemoryWiring::default(),
        logger: options.logger,
        parent_tool_factory: crate::builder::ParentToolSlot::default(),
    });
    let mut builder = Builder::for_workspace(
        shared,
        Arc::clone(&prepared.workspace),
        workspace_path.to_string(),
        mcp_config,
    );
    if options.passphrase_transcripts {
        builder.use_passphrase_transcripts();
    }
    Ok(Composed {
        builder,
        sandbox_settings,
    })
}

/// The process runtime from CLI, environment and configuration, independent of
/// the conversation history being resumed.
pub fn initial_runtime(builder: &Builder) -> Result<Runtime, String> {
    match resolve_initial_runtime(
        &builder.config,
        &builder.environment,
        &builder.overrides,
    ) {
        Ok(runtime) => Ok(runtime),
        Err(error) if error.to_string().starts_with("missing model:") => Err(
            "no model configured; run `otto setup` to create one, or pass --model <provider>/<model_id>"
                .to_string(),
        ),
        Err(error) => Err(builder.redact_error(&error.to_string(), None)),
    }
}

/// The startup runtime for a process that opens a session: the `recorded`
/// selection (of the resumed session, or of the workspace's latest session
/// for a new one) with `--model`, `OTTO_MODEL` and `--thinking` still
/// winning, else [`initial_runtime`]. A recorded model that no longer
/// resolves falls back to [`initial_runtime`] with a warning.
pub fn startup_runtime(
    builder: &Builder,
    recorded: Option<&crate::builder::RecordedSelection>,
) -> Result<(Runtime, Option<String>), String> {
    let Some(recorded) = recorded.filter(|recorded| recorded.has_selector()) else {
        return initial_runtime(builder).map(|runtime| (runtime, None));
    };
    match builder.resolve_recorded(recorded, true) {
        Ok(runtime) => Ok((runtime, None)),
        Err(error) => {
            let runtime = initial_runtime(builder)?;
            let warning = builder.redact_error(
                &format!(
                    "session model {} is unavailable ({error}); using {}",
                    recorded.runtime.profile, runtime.model_selector
                ),
                Some(&runtime),
            );
            Ok((runtime, Some(warning)))
        }
    }
}

/// Selects the memory source and the workspace memory scope when the boundary
/// allows dynamic content, then sets the recall limits. With no
/// `plugin:<package>` backend there is no memory. The error is already
/// redacted; the caller closes what it opened.
pub fn open_memory(
    builder: &mut Builder,
    memory_config: &MemoryRuntime,
    dynamic_content: bool,
) -> Result<(), String> {
    let workspace_path = builder.workspace_path.clone();
    if dynamic_content && memory_config.enabled {
        builder.workspace_scope =
            crate::wiring::workspace_memory_scope(memory_config, &workspace_path)?;
        if let Some(package) = memory_config.plugin_package() {
            // The client is built for each runner, where the plugin runtime exists.
            let shared = builder.shared_mut();
            shared.memory.plugin = Some(crate::wiring::PluginMemorySelection {
                package: package.to_string(),
                required: memory_config.required,
                require_encryption: memory_config.require_encryption,
            });
            shared.memory.usable = true;
        }
    }
    let shared = builder.shared_mut();
    shared.memory.recall_limit = memory_config.max_results;
    shared.memory.recall_token_budget = memory_config.recall_tokens;
    Ok(())
}

#[cfg(test)]
mod tests;
