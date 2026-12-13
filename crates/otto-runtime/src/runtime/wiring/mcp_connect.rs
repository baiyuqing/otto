//! Builder connection of MCP servers.

use super::*;

/// The `/mcp` row of the server `name`, shown under the plugin's logical name
/// when the server comes from a plugin. `era` is `None` until a connection
/// supplies one.
fn server_status(
    plugins: &otto_extension::plugin::Snapshot,
    name: &str,
    transport: &'static str,
    state: otto_mcp::ServerState,
) -> otto_mcp::ServerStatus {
    otto_mcp::ServerStatus {
        name: plugins
            .guards
            .get(name)
            .map_or_else(|| name.to_string(), |g| g.logical_name.clone()),
        transport,
        era: None,
        state,
    }
}

impl Builder {
    pub(crate) fn connecting_mcp_servers(&self) -> Arc<otto_mcp::Servers> {
        let servers = Arc::new(otto_mcp::Servers::default());
        if !self.mcp.enabled {
            return servers;
        }
        let plugins = otto_extension::plugin::Snapshot::load(
            Path::new(&self.home),
            &self.config,
            &self.environment,
        );
        for server in self.mcp.servers.iter().chain(plugins.servers.iter()) {
            servers.push(
                server_status(
                    &plugins,
                    &server.name,
                    transport_label(&server.transport),
                    if server.enabled {
                        otto_mcp::ServerState::Connecting
                    } else {
                        otto_mcp::ServerState::Disabled
                    },
                ),
                None,
            );
        }
        servers
    }

    /// Test entry: connects with the default cancellation grace and the
    /// plugins installed under the builder's home.
    #[cfg(test)]
    pub(crate) async fn connect_mcp(
        &self,
        max_output: usize,
        warnings: &mut (dyn Write + Send),
    ) -> (Vec<ConnectedServer>, Arc<otto_mcp::Servers>) {
        let plugins = otto_extension::plugin::Snapshot::load(
            Path::new(&self.home),
            &self.config,
            &self.environment,
        );
        self.connect_mcp_with_plugins(
            max_output,
            otto_mcp::DEFAULT_CANCELLATION_GRACE,
            warnings,
            &plugins,
        )
        .await
    }

    /// Connects enabled MCP servers concurrently, then processes every outcome
    /// in configuration order so `warnings`, `/mcp` status, and cross-server
    /// tool-name deduplication stay stable and reproducible. Each server's
    /// outcome is pushed to the returned [`otto_mcp::Servers`] handle for
    /// `/mcp`; a disabled or failed server never stops the others, and never
    /// fails the build. Restarting an exited stdio server is out of scope; a
    /// server that later exits stays `Connected` until the process restarts.
    /// A server whose configured secrets already exceed
    /// [`dynamic_redaction_marker`]'s limits is reported `Failed` without
    /// attempting to connect, so an oversized secret never falls back to
    /// blanking every tool result with an empty marker (Finding 5b).
    ///
    /// Returns the connected servers (for [`mcp_adapter_tools`], since
    /// [`otto_mcp::client::Client`] tools cannot be cloned into a second registry)
    /// and the status handle.
    pub(crate) async fn connect_mcp_with_plugins(
        &self,
        max_output: usize,
        cancellation_grace: Duration,
        warnings: &mut (dyn Write + Send),
        plugins: &otto_extension::plugin::Snapshot,
    ) -> (Vec<ConnectedServer>, Arc<otto_mcp::Servers>) {
        let servers = Arc::new(otto_mcp::Servers::default());
        let mut connected: Vec<ConnectedServer> = Vec::new();
        if !self.mcp.enabled {
            return (connected, servers);
        }

        let cancel = CancellationToken::new();
        let connect_timeout = Duration::from_secs(self.mcp.connect_timeout_secs);
        let call_timeout = Duration::from_secs(self.mcp.call_timeout_secs);
        let outcomes = join_all(
            self.mcp
                .servers
                .iter()
                .chain(plugins.servers.iter())
                .cloned()
                .map(|server| {
                    let cancel = cancel.clone();
                    async move {
                        let transport = transport_label(&server.transport);
                        if !server.enabled {
                            return McpConnectOutcome {
                                server,
                                transport,
                                result: McpConnectResult::Disabled,
                            };
                        }
                        let Some(marker) = dynamic_redaction_marker(&server.secrets) else {
                            return McpConnectOutcome {
                                server,
                                transport,
                                result: McpConnectResult::RedactionLimit,
                            };
                        };
                        let result = if plugins.guards.get(&server.name).is_some_and(|g| !g.valid())
                        {
                            Err(otto_mcp::CallError::Transport(
                                "plugin authorization changed before connection".into(),
                            ))
                        } else {
                            self.connect_one(
                                &server,
                                connect_timeout,
                                call_timeout,
                                cancellation_grace,
                                &cancel,
                            )
                            .await
                        };
                        let result = match result {
                            Ok((client, bearer)) => McpConnectResult::Connected(client, bearer),
                            Err(otto_mcp::CallError::NeedsLogin) => McpConnectResult::NeedsLogin,
                            Err(error) => McpConnectResult::Failed(failure_message(
                                &error,
                                &server.secrets,
                                &marker,
                            )),
                        };
                        McpConnectOutcome {
                            server,
                            transport,
                            result,
                        }
                    }
                }),
        )
        .await;

        let mut registered_names: HashSet<String> = HashSet::new();
        for outcome in outcomes {
            let server = outcome.server;
            let transport_kind = outcome.transport;
            match outcome.result {
                McpConnectResult::Disabled => {
                    servers.push(
                        server_status(
                            plugins,
                            &server.name,
                            transport_kind,
                            otto_mcp::ServerState::Disabled,
                        ),
                        None,
                    );
                }
                McpConnectResult::RedactionLimit => {
                    servers.push(
                        server_status(
                            plugins,
                            &server.name,
                            transport_kind,
                            otto_mcp::ServerState::Failed(SECRETS_EXCEED_REDACTION_LIMITS.into()),
                        ),
                        None,
                    );
                    self.log_mcp_failed(
                        &server.name,
                        transport_kind,
                        SECRETS_EXCEED_REDACTION_LIMITS,
                    );
                    let _ = writeln!(
                        warnings,
                        "warning: mcp server {:?} failed to connect: {SECRETS_EXCEED_REDACTION_LIMITS}",
                        server.name
                    );
                }
                McpConnectResult::Connected(client, bearer) => {
                    let client = Arc::new(client);
                    let tool_server: Arc<dyn otto_mcp::ToolServer> =
                        if let Some(authorization) = plugins.guards.get(&server.name) {
                            if !authorization.valid() {
                                client.close().await;
                                let _ = writeln!(
                                    warnings,
                                    "warning: plugin {} authorization changed during connection",
                                    authorization.logical_name
                                );
                                servers.push(
                                    server_status(
                                        plugins,
                                        &server.name,
                                        transport_kind,
                                        otto_mcp::ServerState::Failed(
                                            "plugin authorization changed".into(),
                                        ),
                                    ),
                                    None,
                                );
                                continue;
                            }
                            authorization.watch(&client, &servers);
                            Arc::new(otto_extension::plugin::GuardedServer::new(
                                Arc::clone(&client),
                                authorization.clone(),
                            ))
                        } else {
                            Arc::clone(&client) as Arc<dyn otto_mcp::ToolServer>
                        };
                    let mut secrets = server.secrets.clone();
                    if let Some(bearer) = &bearer {
                        for secret in bearer.secrets() {
                            if !secret.is_empty() && !secrets.contains(&secret) {
                                secrets.push(secret);
                            }
                        }
                    }
                    let (server_tools, tool_warnings) = tools_for(
                        Arc::clone(&tool_server),
                        client.tools(),
                        max_output,
                        secrets.clone(),
                        bearer.clone(),
                    );
                    for warning in &tool_warnings {
                        let _ = writeln!(warnings, "warning: {warning}");
                    }
                    let (keep, dedup_warnings) =
                        dedup_cross_server(&server.name, &server_tools, &mut registered_names);
                    for warning in &dedup_warnings {
                        let _ = writeln!(warnings, "warning: {warning}");
                    }
                    let keep: HashSet<usize> = keep.into_iter().collect();
                    let tool_names: Vec<String> = server_tools
                        .iter()
                        .enumerate()
                        .filter(|(index, _)| keep.contains(index))
                        .map(|(_, tool)| tool.definition().name)
                        .collect();
                    self.logger.info(
                        "mcp_server_connected",
                        &[
                            ("server", server.name.clone()),
                            ("transport", transport_kind.to_string()),
                            ("tools", tool_names.len().to_string()),
                        ],
                    );
                    servers.push(
                        otto_mcp::ServerStatus {
                            era: Some(client.era().clone()),
                            ..server_status(
                                plugins,
                                &server.name,
                                transport_kind,
                                otto_mcp::ServerState::Connected {
                                    tools: tool_names.len(),
                                },
                            )
                        },
                        Some(Arc::clone(&client)),
                    );
                    connected.push(ConnectedServer {
                        server: tool_server,
                        tool_infos: client
                            .tools()
                            .iter()
                            .cloned()
                            .map(|mut info| {
                                if let Some(g) = plugins.guards.get(&server.name) {
                                    info.description = Some(format!(
                                        "[{}] {}",
                                        g.logical_name,
                                        info.description.as_deref().unwrap_or(&info.name)
                                    ));
                                }
                                info
                            })
                            .collect(),
                        secrets,
                        bearer,
                        tool_names,
                    });
                }
                McpConnectResult::NeedsLogin => {
                    servers.push(
                        server_status(
                            plugins,
                            &server.name,
                            transport_kind,
                            otto_mcp::ServerState::NeedsLogin,
                        ),
                        None,
                    );
                    let _ = writeln!(
                        warnings,
                        "warning: mcp server {:?} needs login: run 'otto mcp login {}'",
                        server.name, server.name
                    );
                }
                McpConnectResult::Failed(message) => {
                    self.log_mcp_failed(&server.name, transport_kind, &message);
                    servers.push(
                        server_status(
                            plugins,
                            &server.name,
                            transport_kind,
                            otto_mcp::ServerState::Failed(message.clone()),
                        ),
                        None,
                    );
                    let _ = writeln!(
                        warnings,
                        "warning: mcp server {:?} failed to connect: {message}",
                        server.name
                    );
                }
            }
        }
        (connected, servers)
    }

    /// `message` is the redacted text `/mcp` shows for the failure.
    fn log_mcp_failed(&self, server: &str, transport: &str, message: &str) {
        self.logger.warn(
            "mcp_server_failed",
            &[
                ("server", server.to_string()),
                ("transport", transport.to_string()),
                ("error", message.to_string()),
            ],
        );
    }

    /// Builds the transport for one configured server and connects it.
    /// Returns the OAuth bearer alongside the client, when the server uses
    /// one, so `connect_mcp` can redact its current tokens from tool results
    /// (Finding 6) without `otto_mcp::oauth` gaining a caller outside tests.
    async fn connect_one(
        &self,
        server: &otto_config::McpServerRuntime,
        connect_timeout: Duration,
        call_timeout: Duration,
        cancellation_grace: Duration,
        cancel: &CancellationToken,
    ) -> Result<
        (
            otto_mcp::client::Client,
            Option<Arc<dyn otto_mcp::BearerSource>>,
        ),
        otto_mcp::CallError,
    > {
        otto_mcp::set_client_version(crate::VERSION);
        if otto_tool::project_guard::Guard::for_config(
            &self.config,
            &self.home,
            &self.workspace_path,
        )
        .is_some_and(|g| !g.valid())
        {
            return Err(otto_mcp::CallError::Transport(
                "project executable trust was revoked before connection".into(),
            ));
        }
        match &server.transport {
            McpTransport::Stdio {
                command,
                args,
                env,
                cwd,
            } => {
                if self
                    .config
                    .policy
                    .as_ref()
                    .and_then(|p| p.allowed_mcp_commands.as_ref())
                    .is_some()
                {
                    // Policies name immutable administrator-controlled binaries, never a
                    // PATH lookup or a workspace-owned file at an allowlisted spelling.
                    let path = Path::new(command);
                    for ancestor in path.ancestors() {
                        use std::os::unix::fs::MetadataExt;
                        let info = std::fs::symlink_metadata(ancestor).map_err(|_| {
                            otto_mcp::CallError::Transport(
                                "cannot inspect managed MCP command".into(),
                            )
                        })?;
                        if info.file_type().is_symlink()
                            || info.uid() != 0
                            || info.mode() & 0o022 != 0
                        {
                            return Err(otto_mcp::CallError::Transport("managed MCP command must be administrator-owned and not user-writable".into()));
                        }
                    }
                }
                let transport = otto_mcp::stdio::StdioTransport::spawn_with_grace(
                    command,
                    args,
                    env,
                    Path::new(cwd),
                    cancellation_grace,
                )
                .await?;
                let client = otto_mcp::client::Client::connect_with_grace(
                    server.name.clone(),
                    Box::new(transport),
                    connect_timeout,
                    call_timeout,
                    cancellation_grace,
                    cancel,
                )
                .await?;
                Ok((client, None))
            }
            McpTransport::Http {
                url, headers, auth, ..
            } => {
                let bearer: Option<Arc<dyn otto_mcp::BearerSource>> = match auth {
                    McpAuth::OAuth => Some(Arc::new(otto_mcp::oauth::TokenStore::new(
                        otto_mcp::oauth::token_path(Path::new(&self.home), &server.name),
                    ))),
                    McpAuth::None => None,
                };
                let transport = otto_mcp::http::HttpTransport::new(
                    url.clone(),
                    headers.clone(),
                    bearer.clone(),
                    call_timeout,
                )?;
                let client = otto_mcp::client::Client::connect_with_grace(
                    server.name.clone(),
                    Box::new(transport),
                    connect_timeout,
                    call_timeout,
                    cancellation_grace,
                    cancel,
                )
                .await?;
                Ok((client, bearer))
            }
        }
    }
}
