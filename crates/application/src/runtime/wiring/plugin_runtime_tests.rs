//! Plugin tests that need the runtime composition: MCP servers installed by a
//! plugin are connected through `Builder::connect_mcp`, and plugin bindings
//! feed the captured environment and the redaction set.

use std::collections::{BTreeMap, HashMap};
use std::fs;

use otto_config::{File, PluginBindings};
use otto_core::tool::ToolResult;
use otto_extension::plugin::runtime_name;
use otto_extension::plugin_package::Fixture;
use serde_json::json;
use tokio_util::sync::CancellationToken;

use crate::fixtures;

fn result_text(result: &ToolResult) -> String {
    result.content.clone()
}

#[tokio::test]
async fn shared_runtime_routes_plugin_tools_and_revocation_blocks_parent_and_child() {
    let f = Fixture::new();
    let path = f.package("example");
    f.mcp(
        &path,
        json!({"tools":{"type":"stdio","command":"sh","args":["${PLUGIN_ROOT}/server.sh"]}}),
    );
    fs::write(path.join("server.sh"),r#": > "$PLUGIN_DATA/started"
while IFS= read -r line; do
  id=${line#*'"id":'}; id=${id%%[,\}]*}
  case "$line" in
    *'"method":"server/discover"'*) printf '{"jsonrpc":"2.0","id":%s,"error":{"code":-32601,"message":"no"}}\n' "$id";;
    *'"method":"initialize"'*) printf '{"jsonrpc":"2.0","id":%s,"result":{"protocolVersion":"2025-11-25"}}\n' "$id";;
    *'"method":"tools/list"'*) printf '{"jsonrpc":"2.0","id":%s,"result":{"tools":[{"name":"echo","inputSchema":{"type":"object"}}]}}\n' "$id";;
    *'"method":"tools/call"'*) printf '{"jsonrpc":"2.0","id":%s,"result":{"content":[{"type":"text","text":"fixture response"}]}}\n' "$id";;
  esac
done
"#).unwrap();
    f.install(&path);
    let mut builder = fixtures::builder(f.home.path(), &f.home.path().join("sessions"));
    builder.shared_mut().environment.extend(f.env());
    builder.mcp.enabled = true;
    builder.mcp.connect_timeout_secs = 2;
    let mut warnings = Vec::new();
    let (connected, servers) = builder.connect_mcp(4096, &mut warnings).await;
    let tools = super::mcp_adapter_tools(&connected, 4096);
    assert!(tools.is_empty());
    assert_eq!(servers.status()[0].state, otto_mcp::ServerState::Disabled);
    assert!(!f.service().data_path("example").join("started").exists());
    f.service().change("example", "trust").unwrap();
    let (connected, servers) = builder.connect_mcp(4096, &mut warnings).await;
    let tools = super::mcp_adapter_tools(&connected, 4096);
    assert_eq!(servers.status()[0].name, "example:tools");
    assert!(
        matches!(
            servers.status()[0].state,
            otto_mcp::ServerState::Connected { tools: 1 }
        ),
        "{:?} {}",
        servers.status(),
        String::from_utf8_lossy(&warnings)
    );
    assert!(f.service().data_path("example").join("started").exists());
    let raw = serde_json::value::RawValue::from_string(
        json!({"tool":format!("mcp__{}__echo",runtime_name("example:tools")),"arguments":{}})
            .to_string(),
    )
    .unwrap();
    let call = tools
        .iter()
        .find(|t| t.definition().name == "mcp_call_tool")
        .unwrap();
    assert!(
        result_text(&call.execute(&raw, &CancellationToken::new()).await)
            .contains("fixture response")
    );
    let child = super::mcp_adapter_tools(&connected, 4096);
    f.service().change("example", "revoke").unwrap();
    for call in [
        call,
        child
            .iter()
            .find(|t| t.definition().name == "mcp_call_tool")
            .unwrap(),
    ] {
        let result = call.execute(&raw, &CancellationToken::new()).await;
        assert!(result.is_error);
        assert_eq!(
            result.outcome_override.as_ref().unwrap().effect_certainty,
            otto_core::model::EffectCertainty::NotStarted
        );
        assert!(result_text(&result).contains("authorization was revoked"));
    }
    servers.close().await;
}
#[test]
fn plugin_bindings_participate_in_environment_capture_and_redaction() {
    let mut file = File::default();
    file.plugins.bindings.insert(
        "example:tools".into(),
        PluginBindings {
            env: Some(BTreeMap::from([(
                "TOKEN".into(),
                "${PLUGIN_CREDENTIAL}".into(),
            )])),
            ..Default::default()
        },
    );
    let lookup = HashMap::from([("PLUGIN_CREDENTIAL".into(), "fixture-only-value".into())]);
    let environment = crate::runtime::startup::config_environment(&file, &lookup);
    assert_eq!(
        environment.get("PLUGIN_CREDENTIAL"),
        lookup.get("PLUGIN_CREDENTIAL")
    );
    let root = tempfile::tempdir().unwrap();
    let mut builder = fixtures::builder(root.path(), &root.path().join("sessions"));
    builder.shared_mut().config = file;
    builder.shared_mut().environment = environment;
    let secrets = builder.secret_values(None);
    assert!(secrets.contains(&"PLUGIN_CREDENTIAL".into()));
    assert!(secrets.contains(&"fixture-only-value".into()));
}
