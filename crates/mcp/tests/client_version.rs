//! `set_client_version` and the `clientInfo.version` it controls. This is a
//! separate test binary because the version is a process-wide value that the
//! first call sets.

use serde_json::json;

#[test]
fn the_first_set_client_version_is_reported_in_modern_meta() {
    otto_mcp::set_client_version("1.2.3+0123abc");
    otto_mcp::set_client_version("9.9.9+later");

    let params = otto_mcp::jsonrpc::modern_meta(json!({}));
    assert_eq!(
        params,
        json!({"_meta": {
            "io.modelcontextprotocol/protocolVersion": otto_mcp::MODERN_VERSION,
            "io.modelcontextprotocol/clientCapabilities": {},
            "io.modelcontextprotocol/clientInfo": {"name": "otto", "version": "1.2.3+0123abc"},
        }})
    );
}
