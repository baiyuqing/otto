//! The process composition flow: `run_with_extensions`.

use super::*;

mod terminal;

/// Process entry point for host-provided memory services.
#[allow(clippy::too_many_arguments)]
pub async fn run_with_extensions(
    args: &[String],
    stdin: Box<dyn BufRead + Send + 'static>,
    stdout: &mut (dyn Write + Send),
    stderr: &mut (dyn Write + Send),
    environment_entries: Vec<Vec<u8>>,
    terminal: bool,
    cancel: &CancellationToken,
    terminate: &crate::terminate::Terminate,
    memory_extension: Option<otto::runtime::wiring::MemoryExtension>,
) -> i32 {
    run_process(
        args,
        stdin,
        stdout,
        stderr,
        environment_entries,
        terminal,
        cancel,
        terminate,
        memory_extension,
        None,
    )
    .await
}

/// Binary composition entry point with separately supplied passphrase.
#[doc(hidden)]
#[allow(clippy::too_many_arguments)]
pub async fn run_process(
    args: &[String],
    mut stdin: Box<dyn BufRead + Send + 'static>,
    stdout: &mut (dyn Write + Send),
    stderr: &mut (dyn Write + Send),
    environment_entries: Vec<Vec<u8>>,
    terminal: bool,
    cancel: &CancellationToken,
    terminate: &crate::terminate::Terminate,
    memory_extension: Option<otto::runtime::wiring::MemoryExtension>,
    passphrase: Option<zeroize::Zeroizing<Vec<u8>>>,
) -> i32 {
    let encrypted = passphrase.is_some();
    if passphrase.as_ref().is_some_and(|key| key.is_empty()) {
        return fail(stderr, "OTTO_TRANSCRIPT_KEY must not be empty");
    }
    if environment_entries
        .iter()
        .any(|entry| entry.starts_with(b"OTTO_TRANSCRIPT_KEY="))
    {
        return fail(
            stderr,
            "transcript passphrase must be consumed by the Otto binary",
        );
    }
    if encrypted
        && (!cfg!(feature = "env-encrypted-transcripts")
            || !args.first().is_none_or(|arg| arg.starts_with('-')))
    {
        return fail(stderr, encrypted::UNSUPPORTED);
    }
    if let Some(code) = subcommands::run_subcommand(
        args,
        &mut stdin,
        stdout,
        stderr,
        &environment_entries,
        cancel,
        memory_extension.is_some(),
    )
    .await
    {
        return code;
    }
    let startup_started = Instant::now();
    let mut startup_trace: StartupTrace;

    let mut workflow_flags: Vec<String> = Vec::new();
    let workflow_command = if args.first().is_some_and(|first| first == "workflow") {
        match crate::workflow::parse_invocation(&args[1..]) {
            Ok(crate::workflow::Invocation::Help) => {
                crate::workflow::print_usage(stdout);
                return 0;
            }
            Ok(crate::workflow::Invocation::Command { flags, command }) => {
                workflow_flags = flags;
                Some(command)
            }
            Err(message) => {
                let _ = writeln!(stderr, "{message}");
                return 2;
            }
        }
    } else {
        None
    };
    let eval_command = match eval_gate::parse(args, stderr) {
        Ok(command) => command,
        Err(code) => return code,
    };
    let flag_args: Vec<String> = if workflow_command.is_some() {
        workflow_flags
    } else if let Some(command) = &eval_command {
        eval_gate::startup_flags(command)
    } else {
        args.to_vec()
    };

    let options = match parse_flags(&flag_args, stdout) {
        Ok(Parsed::Help | Parsed::Version) => return 0,
        Ok(Parsed::Options(options)) => *options,
        Err(ParseFailure::Unsafe) => {
            let _ = stderr.write_all(b"otto: invalid command-line arguments\n");
            return 2;
        }
        Err(ParseFailure::Rejected(message)) => {
            let _ = stderr.write_all(message.as_bytes());
            return 2;
        }
    };
    let resume_encrypted = options.resume_path.ends_with(encrypted::SUFFIX);
    if resume_encrypted && !encrypted {
        return fail(stderr, otto::app::ENCRYPTED_RESUME_REQUIRES_KEY);
    }
    if encrypted
        && (options.attach
            || options.serve
            || options.acp
            || options.prompt_set
            || options.no_session
            || options.continue_last
            || options.yolo
            || options.delete_target.is_some()
            || !options.archive_path.is_empty()
            || (!options.resume_path.is_empty() && !resume_encrypted))
    {
        return fail(stderr, encrypted::UNSUPPORTED);
    }
    for warning in options.deprecation_warnings() {
        let _ = stderr.write_all(warning.as_bytes());
    }
    let host_entries = match capture_environment(environment_entries) {
        Ok(entries) => entries,
        Err(message) => return fail(stderr, &message),
    };
    let lookup = match environment_lookup(&host_entries) {
        Ok(lookup) => lookup,
        Err(message) => return fail(stderr, &message),
    };

    startup_trace = StartupTrace::from_lookup(&lookup, startup_started);
    startup_trace.mark("environment");

    let mut loaded = match startup::load(
        &host_entries,
        &lookup,
        &options.config_path,
        options.explicit_config,
        &options.cwd,
        &options.base_url,
    ) {
        Ok(loaded) => loaded,
        Err(message) => return fail(stderr, &message),
    };
    startup_trace.mark("config/load");
    let storage = Arc::new(otto::runtime::storage::Storage::default());
    let configured = match startup::configure(
        &mut loaded,
        &host_entries,
        &lookup,
        &overrides_from(&options),
        &mut *stderr,
    ) {
        Ok(configured) => configured,
        Err(message) => return fail(stderr, &message),
    };

    if (!options.archive_path.is_empty()
        || options.delete_target.is_some()
        || !options.resume_path.is_empty()
        || options.continue_last)
        && !loaded.boundary.allows_dynamic()
    {
        return fail(stderr, SESSION_OPERATION_UNAVAILABLE);
    }

    let mut prompt = options.prompt.clone();
    if options.prompt_set
        && let Some(path) = prompt.strip_prefix('@')
    {
        match std::fs::File::open(path).and_then(read_prompt_bytes) {
            Ok(data) if data.len() > MAX_PROMPT_BYTES => {
                return fail(
                    stderr,
                    &format!(
                        "read prompt: file is too large; maximum is {} bytes",
                        MAX_PROMPT_BYTES
                    ),
                );
            }
            Ok(data) => prompt = String::from_utf8_lossy(&data).into_owned(),
            Err(error) => {
                return fail(
                    stderr,
                    &loaded.boundary.redact(&format!("read prompt: {error}")),
                );
            }
        }
    }

    let workspace_path = match startup::canonical_workspace(&options.cwd, &loaded.boundary) {
        Ok(path) => path,
        Err(message) => return fail(stderr, &message),
    };
    if options.attach {
        return attach::run_attach(
            &options,
            &loaded,
            &configured,
            &storage,
            &workspace_path,
            terminal,
            stdin,
            stdout,
            stderr,
            cancel,
        )
        .await;
    }
    let prepared =
        match startup::prepare_workspace(&loaded, &configured.environment, &workspace_path) {
            Ok(prepared) => prepared,
            Err(message) => return fail(stderr, &message),
        };
    let session_root = &prepared.session_root;
    let eval_roots = eval_command.as_ref().map(|_| {
        eval_gate::roots(
            session_root.clone(),
            workspace_path.clone(),
            loaded.home.clone(),
        )
    });
    if let Some(command) = &eval_command
        && eval_gate::is_dry_run(command)
    {
        return eval_gate::run_dry(command, stdout, stderr);
    }

    if let Some(target) = &options.delete_target {
        return delete::run(
            storage.sessions(),
            session_root,
            &workspace_path,
            target,
            options.delete_force,
            &mut *stdin,
            stdout,
            stderr,
            |text| loaded.boundary.redact(text),
        );
    }

    if !options.archive_path.is_empty() {
        return match storage.sessions().archive(
            session_root,
            &workspace_path,
            &options.archive_path,
        ) {
            Ok(result) => {
                let _ = writeln!(
                    stdout,
                    "Archived: {}",
                    loaded.boundary.redactor().redact_string(&result.path)
                );
                0
            }
            Err(_) => fail(stderr, "archive session: archive session failed"),
        };
    }

    let mut session_path = options.resume_path.clone();
    let mut listed_session_path = false;
    if options.continue_last {
        let listed = match storage
            .sessions()
            .list(session_root, &workspace_path, "", 1)
        {
            Ok(listed) => listed,
            Err(error) => return fail(stderr, &loaded.boundary.redact(&error.to_string())),
        };
        let Some(first) = listed.sessions.first() else {
            return fail(
                stderr,
                &loaded
                    .boundary
                    .redact(&format!("no session found for workspace {workspace_path}")),
            );
        };
        session_path = first.path.clone();
        listed_session_path = true;
    }

    let mut frontend = Frontend::Once;
    if !options.acp && !options.serve && workflow_command.is_none() && eval_command.is_none() {
        let ui_mode = match resolve_ui_mode(&loaded.config, &configured.environment, &options.ui) {
            Ok(mode) => mode,
            Err(error) => return fail(stderr, &loaded.boundary.redact(&error.to_string())),
        };
        if !options.prompt_set {
            frontend = match select_frontend(ui_mode, terminal) {
                Ok(frontend) => frontend,
                Err(message) => return fail(stderr, &loaded.boundary.redact(&message)),
            };
        }
    }

    if encrypted && !matches!(frontend, Frontend::Repl | Frontend::Tui) {
        return fail(stderr, encrypted::UNSUPPORTED);
    }
    #[cfg(feature = "env-encrypted-transcripts")]
    let transcripts = match passphrase {
        Some(key) => match encrypted::Location::resolve(session_root, &workspace_path) {
            Ok(location) => Some(Arc::new(encrypted::Transcripts::new(
                location,
                workspace_path.to_string(),
                key,
            ))),
            Err(message) => return fail(stderr, message),
        },
        None => None,
    };
    let sandbox_driver_override = options.sandbox_set.then(|| options.sandbox.clone());
    // Stderr is free for serve, acp and workflow; the REPL, TUI and one-shot
    // frontends own the terminal or already print warnings there.
    let logger = Arc::new(
        if options.serve || options.acp || workflow_command.is_some() || eval_command.is_some() {
            otto_platform::log::Logger::stderr()
        } else {
            otto_platform::log::Logger::discard()
        },
    );
    let composed = match startup::compose(
        startup::ComposeOptions {
            memory_extension,
            sandbox_driver_override: sandbox_driver_override.clone(),
            no_session: options.no_session || encrypted,
            transcript_only: encrypted,
            // serve, acp and workflow commands also keep `Frontend::Once`.
            headless: frontend == Frontend::Once
                && !options.serve
                && !options.acp
                && workflow_command.is_none()
                && eval_command.is_none(),
            overrides: overrides_from(&options),
            explicit_config: options.explicit_config,
            logger,
        },
        &loaded,
        &configured,
        &host_entries,
        &lookup,
        &storage,
        &prepared,
        &workspace_path,
        &mut *stderr,
    ) {
        Ok(composed) => composed,
        Err(message) => return fail(stderr, &message),
    };
    let sandbox_settings = composed.sandbox_settings;
    let mut builder = composed.builder;

    let mut prepared_initial: Option<Box<dyn otto_session::PreparedSession>> = None;
    let mut metadata = None;
    let encrypted_session: Option<SharedSession> = None;
    #[cfg(feature = "env-encrypted-transcripts")]
    let encrypted_session = if resume_encrypted {
        use otto::app::EncryptedTranscripts as _;
        match transcripts
            .as_ref()
            .map(|transcripts| transcripts.open(&session_path))
        {
            Some(Ok(session)) => {
                let header = session.header();
                metadata = Some(RuntimeMetadata {
                    profile: header.profile,
                    provider: header.provider,
                    model: header.model,
                });
                Some(session)
            }
            Some(Err(message)) => return fail(stderr, &message),
            None => return fail(stderr, encrypted::UNSUPPORTED),
        }
    } else {
        encrypted_session
    };
    if !session_path.is_empty() && !encrypted {
        let create_lease = match builder.create_lease() {
            Ok(create_lease) => create_lease,
            Err(error) => return fail(stderr, &builder.redact_error(&error, None)),
        };
        let repository = builder.storage.sessions();
        let prepared = prepare_session_backend(
            repository,
            session_root,
            &workspace_path,
            &session_path,
            create_lease,
            listed_session_path,
            &mut *stderr,
        );
        let prepared = match prepared {
            Ok(prepared) => prepared,
            Err(error) => {
                return fail(stderr, &builder.redact_error(&error, None));
            }
        };
        let info = prepared.info();
        metadata = Some(RuntimeMetadata {
            profile: info.profile.clone(),
            provider: info.provider.clone(),
            model: info.model.clone(),
        });
        prepared_initial = Some(prepared);
    }

    let initial_runtime = if options.serve {
        otto_core::config::resolve::resolve_server_bootstrap(
            &builder.config,
            &builder.environment,
            &builder.overrides,
        )
        .map_err(|error| builder.redact_error(&error.to_string(), None))
    } else {
        startup::initial_runtime(&builder, metadata.as_ref())
    };
    let resolved = match initial_runtime {
        Ok(runtime) => runtime,
        Err(message) => return fail(stderr, &message),
    };

    if resume_encrypted
        && metadata.as_ref().is_some_and(|saved| {
            saved.provider != resolved.provider_type
                || saved.profile != resolved.model_selector.to_string()
                || saved.model != resolved.model
        })
    {
        return fail(stderr, otto::app::ENCRYPTED_RUNTIME_MISMATCH);
    }

    // The evaluation needs the provider and the redactor only: no sandbox and no memory.
    if let (Some(command), Some(roots)) = (&eval_command, &eval_roots) {
        return eval_gate::run(command, &builder, &resolved, roots, stdout, stderr, cancel).await;
    }

    // `elevate` is REPL/TUI-specific here (an interactive frontend or a
    // server both need `/approve`); `load_workspace` always passes `true`,
    // because every workspace `otto serve` loads at runtime needs the same
    // support the startup workspace gets.
    let elevate = !encrypted && (options.serve || options.acp || frontend != Frontend::Once);
    let composed = startup::compose_workspace_sandbox(
        &mut builder,
        &sandbox_settings,
        Path::new(&loaded.config_path),
        options.explicit_config,
        sandbox_driver_override.as_deref(),
        &resolved.api_key_env,
        elevate,
        cancel,
        stderr,
    )
    .await;
    startup_trace.mark("sandbox/open");
    // Composition's only await is the sandbox open above; nothing after it
    // can move `cancel` from unset to set, so one check here covers both the
    // switch and the (synchronous) elevation/reloader construction.
    if cancel.is_cancelled() {
        let _ = composed.control.close().await;
        return 130;
    }
    let control = composed.control;
    let approval_executor = composed.approval_executor;
    let approval_environment = composed.approval_environment;
    let reloader = composed.reloader;

    let dynamic_content = builder.boundary_allows_dynamic(Some(&resolved));
    if (encrypted
        || prepared_initial.is_some()
        || options.serve
        || options.acp
        || workflow_command.is_some())
        && !dynamic_content
    {
        let _ = control.close().await;
        return fail(stderr, SESSION_OPERATION_UNAVAILABLE);
    }
    if !encrypted
        && let Err(message) = startup::open_memory(
            &mut builder,
            &prepared.memory_config,
            &resolved,
            dynamic_content,
            &loaded.home,
            stderr,
        )
    {
        let _ = control.close().await;
        return fail(stderr, &message);
    }
    startup_trace.mark("memory/open");
    let memory_service = Arc::clone(&builder.memory.service);
    let memory_client = builder.memory.client.clone();
    if cancel.is_cancelled() {
        let _ = control.close().await;
        return 130;
    }

    if let Some(command) = workflow_command {
        let builder = Arc::new(builder);
        let controller =
            crate::workflow::build_controller(Arc::clone(&builder), &resolved, stderr).await;
        let result = match controller {
            Ok(controller) => {
                let result =
                    crate::workflow::run_interruptible(command, &controller, stdout, cancel).await;
                controller.close().await;
                result
            }
            Err(error) => Err(error),
        };
        let sandbox_error = control.close().await;
        let approval_error = approval_executor
            .as_ref()
            .map(|executor| executor.close())
            .transpose()
            .err();
        let memory_error = match &memory_client {
            Some(client) => client.close(&CancellationToken::new()).await.err(),
            None => None,
        };
        let _ = memory_service.close();
        if let Some(error) = memory_error {
            return fail(stderr, &format!("close memory: {error}"));
        }
        if sandbox_error.is_err() || approval_error.is_some() {
            return fail(stderr, "close sandbox: sandbox runtime close failed");
        }
        return match result {
            Ok(exit) => exit,
            Err(error) => fail(stderr, &builder.redact_error(&error, Some(&resolved))),
        };
    }

    if options.acp {
        let builder = Arc::new(builder);
        let exit = crate::acp::run(
            crate::acp::AcpOptions {
                builder,
                runtime: resolved,
                workspace: PathBuf::from(&workspace_path),
                control,
                reloader,
                terminate,
            },
            stdin,
            stdout,
            stderr,
            cancel,
        )
        .await;
        if approval_executor
            .as_ref()
            .is_some_and(|executor| executor.close().is_err())
        {
            return fail(stderr, "close sandbox: sandbox runtime close failed");
        }
        return exit;
    }

    if options.serve {
        let resolved_listen = resolve_server(
            &loaded.config,
            &configured.environment,
            &options.socket,
            &options.listen,
        )
        .and_then(|mut listen| {
            // Both flags bind both listeners; `resolve_server` keeps
            // only the TCP one when both overrides are given.
            if options.socket_set && options.listen_set {
                listen.socket =
                    resolve_server(&loaded.config, &configured.environment, &options.socket, "")?
                        .socket;
            }
            Ok(listen)
        });
        let listen = match resolved_listen {
            Ok(listen) => listen,
            Err(error) => {
                let _ = control.close().await;
                return fail(stderr, &builder.redact_error(&error.to_string(), None));
            }
        };
        let exit = serve::run(
            serve::ServeOptions {
                builder,
                runtime: resolved,
                listen,
                server_token: lookup.get("OTTO_SERVER_TOKEN").cloned().unwrap_or_default(),
                control,
                reloader,
                delivery_setup_executor: approval_executor.clone(),
                delivery_setup_environment: approval_environment.clone(),
                terminate,
            },
            stdout,
            stderr,
            cancel,
        )
        .await;
        if approval_executor
            .as_ref()
            .is_some_and(|executor| executor.close().is_err())
        {
            return fail(stderr, "close sandbox: sandbox runtime close failed");
        }
        return exit;
    }

    let activated = if let Some(session) = encrypted_session {
        Ok((session, Vec::new()))
    } else if encrypted {
        #[cfg(feature = "env-encrypted-transcripts")]
        {
            match transcripts.as_ref() {
                Some(transcripts) => transcripts
                    .create(&resolved)
                    .map(|session| (session, Vec::new()))
                    .map_err(str::to_owned),
                None => Err(encrypted::UNSUPPORTED.to_owned()),
            }
        }
        #[cfg(not(feature = "env-encrypted-transcripts"))]
        {
            Err(encrypted::UNSUPPORTED.to_owned())
        }
    } else {
        activate_initial_session(&builder, prepared_initial, dynamic_content, &resolved).await
    };
    let (initial_session, warnings) = match activated {
        Ok(activated) => activated,
        Err(message) => {
            let _ = control.close().await;
            return fail(stderr, &message);
        }
    };
    startup_trace.mark("session/activate");
    if encrypted {
        let _ = writeln!(
            stderr,
            "Encrypted transcript: {}",
            initial_session.handle().path().escape_debug()
        );
    }
    for warning in &warnings {
        let _ = writeln!(stderr, "warning: {warning}");
    }
    if cancel.is_cancelled() {
        let _ = initial_session.close();
        let _ = control.close().await;
        return 130;
    }

    let background_mcp = !encrypted
        && frontend != Frontend::Once
        && dynamic_content
        && builder.mcp.enabled
        && builder.mcp.servers.iter().any(|server| server.enabled);
    let trace_runner_build = startup_trace.is_enabled();
    let runner_result = if encrypted || background_mcp {
        builder
            .build_runner_without_mcp_with_trace(&initial_session, &resolved, trace_runner_build)
            .await
    } else {
        builder
            .build_runner_with_trace(&initial_session, &resolved, trace_runner_build)
            .await
    };
    let (runner, runner_trace) = match runner_result {
        Ok(runner) => runner,
        Err(message) => {
            let _ = initial_session.close();
            let _ = control.close().await;
            if cancel.is_cancelled() {
                return 130;
            }
            return fail(stderr, &message);
        }
    };
    startup_trace.extend(runner_trace);
    startup_trace.mark("runner/build");
    if let Err(message) = builder.update_session_runtime(&initial_session, &resolved) {
        runner.close();
        initial_session.close_resources().await;
        let _ = initial_session.close();
        let _ = control.close().await;
        if cancel.is_cancelled() {
            return 130;
        }
        return fail(stderr, &message);
    }
    if cancel.is_cancelled() {
        runner.close();
        initial_session.close_resources().await;
        let _ = initial_session.close();
        let _ = control.close().await;
        return 130;
    }

    // The builder moves into the controller, so the redactor the tail needs
    // is taken while it is still borrowable.
    let tail_redactor = boundary::secret_redactor(&builder.boundary_inputs(), Some(&resolved));
    let info = builder.runtime_info(&resolved);
    let controller = Controller::new(builder, dynamic_content, initial_session, runner, info);
    #[cfg(feature = "env-encrypted-transcripts")]
    let controller = match transcripts {
        Some(transcripts) => controller
            .with_encrypted_transcripts(transcripts as Arc<dyn otto::app::EncryptedTranscripts>),
        None => controller,
    };
    // One process sandbox serves every controller, so each one reports the live
    // state rather than the value captured when it was built.
    let controller = match &reloader {
        Some(reloader) => controller.with_sandbox_control(
            Arc::clone(reloader) as Arc<dyn otto::sandbox::control::SandboxControl>
        ),
        None => controller,
    };
    let controller = Arc::new(controller);
    // `--yolo` is the startup form of `/permissions yolo`: it stores the mode of the
    // session this process opens, exactly as the command does.
    if options.yolo {
        let scope = controller.approval_scope();
        if let Err(error) = controller
            .approval_service()
            .set_mode(&scope, otto_core::approval::ApprovalMode::Yolo)
        {
            let _ = control.close().await;
            return fail(stderr, &redact_with(&tail_redactor, &error.to_string()));
        }
    }
    terminal::run(
        controller,
        frontend,
        encrypted,
        background_mcp,
        &resolved,
        &lookup,
        &mut startup_trace,
        terminal,
        &options,
        &workspace_path,
        &prompt,
        &loaded.config.ui.observer,
        stdin,
        stdout,
        stderr,
        cancel,
        terminate,
        &tail_redactor,
        &control,
        approval_executor.as_ref(),
        memory_client.as_ref(),
        &memory_service,
    )
    .await
}
