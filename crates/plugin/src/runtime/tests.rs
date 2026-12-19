//! Tests of `Snapshot::load`, `Snapshot::provenance`, `Authorization`,
//! `GuardedServer` and `package_environment`.
use super::*;
use crate::plugin_package::Fixture;
use otto_config::PluginBindings;
use otto_mcp::{
    ContentBlock, Outbound, ServerState, ServerStatus, Servers, Transport, client::Client, jsonrpc,
};
use serde_json::{Value, json};
use std::{
    fs,
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
    time::Instant,
};

/// Answers the modern handshake with an empty tool list and every
/// `tools/call` with one text block. Records closes and `tools/call` requests.
struct FakeTransport {
    closed: Arc<AtomicBool>,
    calls: Arc<AtomicUsize>,
}

#[async_trait::async_trait]
impl Transport for FakeTransport {
    async fn request(
        &self,
        outbound: Outbound,
        _cancel: &CancellationToken,
    ) -> Result<Result<Value, jsonrpc::RpcError>, CallError> {
        Ok(Ok(match outbound.method.as_str() {
            "tools/list" => json!({"tools": []}),
            "tools/call" => {
                self.calls.fetch_add(1, Ordering::SeqCst);
                json!({"content": [{"type": "text", "text": "fake result"}]})
            }
            _ => json!({}),
        }))
    }
    async fn notify(&self, _outbound: Outbound) -> Result<(), CallError> {
        Ok(())
    }
    async fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
    }
}

struct Connected {
    client: Arc<Client>,
    closed: Arc<AtomicBool>,
    calls: Arc<AtomicUsize>,
}

async fn connect(name: &str) -> Connected {
    let closed = Arc::new(AtomicBool::new(false));
    let calls = Arc::new(AtomicUsize::new(0));
    let transport = FakeTransport {
        closed: closed.clone(),
        calls: calls.clone(),
    };
    let client = Client::connect(
        name.into(),
        Box::new(transport),
        Duration::from_secs(5),
        Duration::from_secs(5),
        &CancellationToken::new(),
    )
    .await
    .unwrap();
    Connected {
        client: Arc::new(client),
        closed,
        calls,
    }
}

/// Installs package `example` with the stdio server `tools` (`command = "sh"`).
fn install_server_package(f: &Fixture) -> Installed {
    let path = f.package("example");
    f.mcp(&path, json!({"tools":{"type":"stdio","command":"sh"}}));
    f.install(&path)
}

/// The guard of server `example:tools` from a fresh snapshot.
fn guard(f: &Fixture) -> Authorization {
    let snapshot = Snapshot::load(f.home.path(), &File::default(), &f.env());
    snapshot.guards[&internal_name("example:tools")].clone()
}

// `valid` also reads the managed policy at `managed_path()`. The test machine
// has no managed policy file, so only the trust record decides.
#[test]
fn authorization_is_valid_only_while_the_digest_is_trusted() {
    let f = Fixture::new();
    install_server_package(&f);
    assert!(!guard(&f).valid(), "untrusted");
    f.service().change("example", "trust").unwrap();
    let trusted = guard(&f);
    assert_eq!(trusted.logical_name, "example:tools");
    assert!(trusted.valid(), "trusted");
    f.service().change("example", "revoke").unwrap();
    assert!(!trusted.valid(), "revoked");
}

#[tokio::test]
async fn guarded_server_reports_the_client_name_and_forwards_trusted_calls() {
    let f = Fixture::new();
    install_server_package(&f);
    f.service().change("example", "trust").unwrap();
    let name = internal_name("example:tools");
    let connected = connect(&name).await;
    let server = GuardedServer::new(connected.client.clone(), guard(&f));
    assert_eq!(server.name(), name);
    let outcome = server
        .call("echo", json!({}), &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(
        outcome.content,
        [ContentBlock::Text {
            text: "fake result".into()
        }]
    );
    assert!(!outcome.is_error);
    assert_eq!(connected.calls.load(Ordering::SeqCst), 1);
    assert!(!connected.closed.load(Ordering::SeqCst));
}

#[tokio::test]
async fn guarded_server_refuses_and_closes_after_revocation() {
    let f = Fixture::new();
    install_server_package(&f);
    f.service().change("example", "trust").unwrap();
    let connected = connect(&internal_name("example:tools")).await;
    let server = GuardedServer::new(connected.client.clone(), guard(&f));
    f.service().change("example", "revoke").unwrap();
    let result = server
        .call("echo", json!({}), &CancellationToken::new())
        .await;
    assert!(
        matches!(result, Err(CallError::PluginUnauthorized)),
        "{:?}",
        result.map(|o| o.content)
    );
    assert_eq!(connected.calls.load(Ordering::SeqCst), 0);
    assert!(connected.closed.load(Ordering::SeqCst));
}

#[tokio::test]
async fn watch_closes_the_client_and_marks_the_server_failed_after_revocation() {
    let f = Fixture::new();
    install_server_package(&f);
    f.service().change("example", "trust").unwrap();
    let authorization = guard(&f);
    let connected = connect(&internal_name("example:tools")).await;
    let servers = Arc::new(Servers::default());
    servers.push(
        ServerStatus {
            name: "example:tools".into(),
            transport: "stdio",
            era: None,
            state: ServerState::Connected { tools: 0 },
        },
        Some(connected.client.clone()),
    );
    f.service().change("example", "revoke").unwrap();
    authorization.watch(&connected.client, &servers);
    // The watcher checks once per second; allow ten checks.
    let deadline = Instant::now() + Duration::from_secs(10);
    while servers.status()[0].state == (ServerState::Connected { tools: 0 }) {
        assert!(Instant::now() < deadline, "watcher did not mark the server");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(
        servers.status()[0].state,
        ServerState::Failed("plugin authorization revoked or package changed".into())
    );
    assert!(connected.closed.load(Ordering::SeqCst));
}

#[test]
fn snapshot_rejects_a_registry_entry_whose_snapshot_manifest_has_another_name() {
    let f = Fixture::new();
    f.install(&f.package("example"));
    // A registry entry `other` that points at the snapshot of `example`.
    let registry = f.home.path().join(".otto/plugins/registry.json");
    let mut value: Value = serde_json::from_str(&fs::read_to_string(&registry).unwrap()).unwrap();
    let mut other = value["packages"]["example"].clone();
    other["name"] = json!("other");
    other["package"]["name"] = json!("other");
    value["packages"]["other"] = other;
    fs::write(&registry, value.to_string()).unwrap();
    let snapshot = Snapshot::load(f.home.path(), &File::default(), &f.env());
    assert_eq!(
        snapshot.diagnostics,
        ["plugin other: invalid snapshot manifest"]
    );
    let names: Vec<_> = snapshot.packages.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["example"]);
}

#[test]
fn package_without_executables_loads_without_a_trust_diagnostic() {
    let f = Fixture::new();
    f.install(&f.package("example"));
    let snapshot = Snapshot::load(f.home.path(), &File::default(), &f.env());
    assert_eq!(snapshot.diagnostics, Vec::<String>::new());
    assert_eq!(snapshot.packages.len(), 1);
}

#[test]
fn untrusted_mcp_server_is_disabled_with_a_diagnostic_until_trusted() {
    let f = Fixture::new();
    install_server_package(&f);
    let snapshot = Snapshot::load(f.home.path(), &File::default(), &f.env());
    assert_eq!(
        snapshot.diagnostics,
        ["plugin example:tools: MCP disabled; run otto plugin trust example"]
    );
    assert!(!snapshot.servers[0].enabled);
    f.service().change("example", "trust").unwrap();
    let snapshot = Snapshot::load(f.home.path(), &File::default(), &f.env());
    assert_eq!(snapshot.diagnostics, Vec::<String>::new());
    assert!(snapshot.servers[0].enabled);
}

fn stdio_args(snapshot: &Snapshot) -> Vec<String> {
    assert_eq!(snapshot.servers.len(), 1, "{:?}", snapshot.diagnostics);
    let McpTransport::Stdio { args, .. } = &snapshot.servers[0].transport else {
        panic!("stdio")
    };
    args.clone()
}

// Only legacy (`claude`, `codex`) packages expand `${CLAUDE_PLUGIN_ROOT}`.
#[test]
fn legacy_root_placeholder_expands_only_in_legacy_packages() {
    let f = Fixture::new();
    let path = f.package("native");
    f.mcp(
        &path,
        json!({"tools":{"type":"stdio","command":"sh","args":["${CLAUDE_PLUGIN_ROOT}/server.sh"]}}),
    );
    f.install(&path);
    let snapshot = Snapshot::load(f.home.path(), &File::default(), &f.env());
    assert_eq!(stdio_args(&snapshot), ["${CLAUDE_PLUGIN_ROOT}/server.sh"]);

    let f = Fixture::new();
    let path = f.package("legacy");
    fs::remove_file(path.join("plugin.json")).unwrap();
    fs::create_dir(path.join(".claude-plugin")).unwrap();
    fs::write(
        path.join(".claude-plugin/plugin.json"),
        json!({
            "name":"legacy",
            "mcpServers":{"tools":{"command":"sh","args":["${CLAUDE_PLUGIN_ROOT}/server.sh"]}}
        })
        .to_string(),
    )
    .unwrap();
    let installed = f.install(&path);
    let snapshot = Snapshot::load(f.home.path(), &File::default(), &f.env());
    let root = fs::canonicalize(f.service().package_path(&installed.digest)).unwrap();
    assert_eq!(
        stdio_args(&snapshot),
        [format!("{}/server.sh", root.display())]
    );
}

#[test]
fn provenance_lists_name_version_digest_and_commit_as_json() {
    assert_eq!(Snapshot::default().provenance(), "[]");
    let f = Fixture::new();
    let installed = f.install(&f.package("example"));
    let snapshot = Snapshot::load(f.home.path(), &File::default(), &f.env());
    let provenance: Value = serde_json::from_str(&snapshot.provenance()).unwrap();
    assert_eq!(
        provenance,
        json!([{
            "name": "example",
            "version": "1.0.0",
            "digest": installed.digest,
            "commit": null
        }])
    );
}

#[test]
fn package_binding_rejects_each_mcp_only_field_alone() {
    let environment = HashMap::from([("PACKAGE_BOUND_VAR".into(), "test-bound-value".into())]);
    for binding in [
        PluginBindings {
            headers: Some([("X".into(), "${PACKAGE_BOUND_VAR}".into())].into()),
            ..Default::default()
        },
        PluginBindings {
            auth: Some("oauth".into()),
            ..Default::default()
        },
        PluginBindings {
            oauth_client_id: Some("fixture-client".into()),
            ..Default::default()
        },
        PluginBindings {
            oauth_scopes: Some(vec!["read".into()]),
            ..Default::default()
        },
    ] {
        let mut file = File::default();
        file.plugins.bindings.insert("alpha".into(), binding);
        assert_eq!(
            package_environment(&file, "alpha", &environment),
            Err("invalid credential binding for package alpha: only env is allowed".into())
        );
    }
}
