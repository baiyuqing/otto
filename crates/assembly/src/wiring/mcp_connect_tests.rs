//! Connection gates of `Builder::connect_one` (project executable trust and
//! the managed MCP command ownership check), and the era and redaction
//! secrets that `Builder::connect_mcp_with_plugins` records for a connected
//! server.

use super::mcp_tests::builder_with_servers;
use super::*;
use crate::mcp_server_fixture_tests::shell_mcp_server;
use otto_config::{McpAuth, McpServerRuntime};

const MANAGED_COMMAND: &str =
    "managed MCP command must be administrator-owned and not user-writable";
const REVOKED: &str = "project executable trust was revoked before connection";

/// Connects every configured server, then closes them; returns the
/// connected servers and the `/mcp` status rows.
async fn connect(builder: &Builder) -> (Vec<ConnectedServer>, Vec<otto_mcp::ServerStatus>) {
    let mut warnings = Vec::new();
    let (connected, servers) = builder.connect_mcp(65536, &mut warnings).await;
    let status = servers.status();
    servers.close().await;
    (connected, status)
}

fn connected_with_one_tool() -> otto_mcp::ServerState {
    otto_mcp::ServerState::Connected { tools: 1 }
}

fn failed(message: &str) -> otto_mcp::ServerState {
    otto_mcp::ServerState::Failed(message.to_string())
}

/// `server` with its stdio command replaced by `command`.
fn with_command(mut server: McpServerRuntime, command: &str) -> McpServerRuntime {
    if let McpTransport::Stdio {
        command: current, ..
    } = &mut server.transport
    {
        *current = command.to_string();
    }
    server
}

fn managed_commands(builder: &mut Builder, commands: Vec<String>) {
    builder.shared_mut().config.policy = Some(otto_config::layered::ManagedPolicy {
        allowed_mcp_commands: Some(commands),
        ..Default::default()
    });
}

#[tokio::test]
async fn a_connected_status_carries_the_negotiated_era() {
    let directory = tempfile::tempdir().expect("directory");
    let builder = builder_with_servers(
        directory.path(),
        vec![shell_mcp_server("legacy", directory.path())],
    );
    let (_connected, status) = connect(&builder).await;
    assert_eq!(
        status,
        [otto_mcp::ServerStatus {
            name: "legacy".into(),
            transport: "stdio",
            era: Some(otto_mcp::Era::Legacy(otto_mcp::LEGACY_VERSION.into())),
            state: connected_with_one_tool(),
        }]
    );
}

/// A guard that only requires the sandbox is valid, so the server connects.
#[tokio::test]
async fn a_valid_project_guard_lets_the_server_connect() {
    let directory = tempfile::tempdir().expect("directory");
    let mut builder = builder_with_servers(
        directory.path(),
        vec![shell_mcp_server("guarded", directory.path())],
    );
    builder.shared_mut().config.policy = Some(otto_config::layered::ManagedPolicy {
        require_sandbox: Some(true),
        ..Default::default()
    });
    let (_connected, status) = connect(&builder).await;
    assert_eq!(status[0].state, connected_with_one_tool());
}

/// Project executables without an authorized digest make the guard invalid:
/// the server is refused before its process starts.
#[tokio::test]
async fn an_unauthorized_project_executable_trust_refuses_the_connection() {
    let directory = tempfile::tempdir().expect("directory");
    let start_log = directory.path().join("starts.log");
    let mut builder = builder_with_servers(
        directory.path(),
        vec![
            crate::mcp_server_fixture_tests::shell_mcp_server_with_start_log(
                "guarded",
                directory.path(),
                Some(&start_log),
            ),
        ],
    );
    builder.shared_mut().config.project_executables = Some(true);
    let (connected, status) = connect(&builder).await;
    assert!(connected.is_empty());
    assert_eq!(status[0].state, failed(REVOKED));
    assert!(!start_log.exists(), "the server process was started");
}

/// The real (symlink-free) path of `/bin/sh` is administrator-owned and not
/// group- or world-writable, as is each directory above it, so a managed
/// policy lets it start.
#[tokio::test]
async fn an_administrator_owned_managed_command_connects() {
    let directory = tempfile::tempdir().expect("directory");
    let shell = std::fs::canonicalize("/bin/sh").expect("shell path");
    let shell = shell.to_str().expect("utf-8 shell path").to_string();
    let server = with_command(shell_mcp_server("managed", directory.path()), &shell);
    let mut builder = builder_with_servers(directory.path(), vec![server]);
    managed_commands(&mut builder, vec![shell]);
    let (_connected, status) = connect(&builder).await;
    assert_eq!(status[0].state, connected_with_one_tool());
}

/// A command file owned by the test user is refused, whether it is named
/// through the temporary directory as given (which may pass through an
/// administrator-owned symlink such as `/tmp`) or through its real path
/// (which may pass through a sticky, world-writable `/private/tmp`). The file
/// itself is mode 0o755, so only its owner makes it unacceptable.
#[tokio::test]
async fn a_user_owned_managed_command_is_refused_before_it_starts() {
    use std::os::unix::fs::PermissionsExt;
    let directory = tempfile::tempdir().expect("directory");
    let started = directory.path().join("started");
    let script = directory.path().join("server");
    std::fs::write(
        &script,
        format!("#!/bin/sh\n: > '{}'\nexit 0\n", started.display()),
    )
    .expect("script");
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).expect("mode");
    let real = std::fs::canonicalize(&script).expect("real path");
    for command in [script, real] {
        let command = command.to_str().expect("utf-8 path").to_string();
        let server = with_command(shell_mcp_server("managed", directory.path()), &command);
        let mut builder = builder_with_servers(directory.path(), vec![server]);
        managed_commands(&mut builder, vec![command.clone()]);
        let (connected, status) = connect(&builder).await;
        assert!(connected.is_empty(), "{command}");
        assert_eq!(status[0].state, failed(MANAGED_COMMAND), "{command}");
        assert!(!started.exists(), "{command} was started");
    }
}

/// A JSON-RPC response for `request`: `result` for requests with an id, an
/// empty 202 for notifications.
fn mcp_reply(request: &otto_faults::http::Request) -> String {
    let body: serde_json::Value = serde_json::from_str(&request.body).unwrap_or_default();
    let Some(id) = body.get("id").cloned() else {
        return otto_faults::http::status_response(202, "");
    };
    let result = match body["method"].as_str() {
        Some("tools/list") => {
            serde_json::json!({"tools": [{"name": "echo", "inputSchema": {"type": "object"}}]})
        }
        _ => serde_json::json!({}),
    };
    otto_faults::http::json_response(
        &serde_json::json!({"jsonrpc": "2.0", "id": id, "result": result}).to_string(),
    )
}

/// The current OAuth access and refresh tokens are added to the configured
/// secrets once each: a token already configured is not repeated.
#[tokio::test]
async fn oauth_tokens_join_the_configured_secrets_once() {
    let home = tempfile::tempdir().expect("home");
    let server = otto_faults::http::spawn(mcp_reply).await;
    let token_path = otto_mcp::oauth::token_path(home.path(), "remote");
    std::fs::create_dir_all(token_path.parent().unwrap()).expect("token directory");
    let url = format!("{}/mcp", server.url);
    std::fs::write(
        &token_path,
        serde_json::json!({
            "access_token": "tok-access",
            "refresh_token": "tok-refresh",
            "expiry": null,
            "client_id": "client-1",
            "token_endpoint": format!("{}/token", server.url),
            "resource": url,
            "scope": null
        })
        .to_string(),
    )
    .expect("token file");
    let builder = builder_with_servers(
        home.path(),
        vec![McpServerRuntime {
            name: "remote".into(),
            enabled: true,
            transport: McpTransport::Http {
                url,
                headers: Vec::new(),
                auth: McpAuth::OAuth,
                oauth_client_id: None,
                oauth_scopes: Vec::new(),
            },
            secrets: vec!["tok-access".into()],
        }],
    );
    let (connected, status) = connect(&builder).await;
    assert_eq!(status[0].state, connected_with_one_tool());
    assert_eq!(status[0].era, Some(otto_mcp::Era::Modern));
    assert_eq!(connected.len(), 1);
    assert_eq!(connected[0].secrets, ["tok-access", "tok-refresh"]);
    assert_eq!(
        server.requests()[0].header("authorization"),
        "Bearer tok-access"
    );
}
