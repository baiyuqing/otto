//! JSON-RPC 2.0 message types and the modern `_meta` builder.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{CallOutcome, ContentBlock, Era, LEGACY_VERSION, MODERN_VERSION, ToolInfo};

/// Request ids this client allocates are integers; incoming ids may be number, string or null.
pub type RequestId = Value;

/// A JSON-RPC request as sent to the server.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Request {
    jsonrpc: &'static str,
    id: RequestId,
    method: String,
    params: Value,
}

impl Request {
    /// Build a request with the given id, method, and parameters.
    pub fn new(id: i64, method: &str, params: Value) -> Self {
        Self {
            jsonrpc: "2.0",
            id: json!(id),
            method: method.to_string(),
            params,
        }
    }
}

/// A JSON-RPC notification as sent to the server (no response expected).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Notification {
    jsonrpc: &'static str,
    method: String,
    #[serde(skip_serializing_if = "is_null")]
    params: Value,
}

fn is_null(v: &Value) -> bool {
    v.is_null()
}

impl Notification {
    /// Build a notification with the given method and parameters.
    /// Params are omitted from serialization if null.
    pub fn new(method: &str, params: Value) -> Self {
        Self {
            jsonrpc: "2.0",
            method: method.to_string(),
            params,
        }
    }
}

/// An incoming JSON-RPC message. Batches and messages with both result and error are rejected.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Incoming {
    Response {
        id: RequestId,
        result: Value,
    },
    Error {
        id: RequestId,
        error: RpcError,
    },
    Notification {
        method: String,
        params: Value,
    },
    Request {
        id: RequestId,
        method: String,
        params: Value,
    },
}

/// A JSON-RPC error object as the server sent it. Untrusted data.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RpcError {
    pub code: i64,
    #[serde(default)]
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

/// Error codes defined by JSON-RPC 2.0 spec extensions.
pub(crate) const UNSUPPORTED_PROTOCOL_VERSION: i64 = -32020;
pub const METHOD_NOT_FOUND: i64 = -32601;
pub const INVALID_PARAMS: i64 = -32602;

/// Parse a single JSON-RPC message text. Rejects batches, missing jsonrpc: "2.0", and messages with both result and error.
pub(crate) fn parse_incoming(text: &str) -> Result<Incoming, String> {
    let value: Value = serde_json::from_str(text).map_err(|e| format!("invalid json: {}", e))?;

    // Reject batches (arrays)
    if value.is_array() {
        return Err("batch requests not supported".to_string());
    }

    let message_object = value
        .as_object()
        .ok_or_else(|| "message must be an object".to_string())?;

    // Check jsonrpc field
    if message_object.get("jsonrpc").and_then(|v| v.as_str()) != Some("2.0") {
        return Err("missing or invalid jsonrpc: expected \"2.0\"".to_string());
    }

    // Reject if both result and error are present
    if message_object.contains_key("result") && message_object.contains_key("error") {
        return Err("message must not have both result and error".to_string());
    }

    let id = message_object.get("id").cloned();
    let method = message_object
        .get("method")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());

    if let Some(result) = message_object.get("result") {
        // Response with result
        let id = id.ok_or_else(|| "response missing id".to_string())?;
        Ok(Incoming::Response {
            id,
            result: result.clone(),
        })
    } else if let Some(error) = message_object.get("error") {
        // Response with error
        let id = id.ok_or_else(|| "error response missing id".to_string())?;
        let error: RpcError =
            serde_json::from_value(error.clone()).map_err(|e| format!("invalid error: {}", e))?;
        Ok(Incoming::Error { id, error })
    } else if let Some(method) = method {
        if let Some(id) = id {
            // Request (has id)
            Ok(Incoming::Request {
                id,
                method,
                params: message_object.get("params").cloned().unwrap_or(Value::Null),
            })
        } else {
            // Notification (no id)
            Ok(Incoming::Notification {
                method,
                params: message_object.get("params").cloned().unwrap_or(Value::Null),
            })
        }
    } else {
        Err("message missing method or result/error".to_string())
    }
}

/// Insert modern protocol metadata into params. Returns params if already empty, or merges into existing _meta.
pub fn modern_meta(params: Value) -> Value {
    let mut params_object = if params.is_null() {
        serde_json::Map::new()
    } else {
        params.as_object().cloned().unwrap_or_default()
    };

    let mut meta = params_object
        .get("_meta")
        .and_then(|v| v.as_object())
        .cloned()
        .unwrap_or_default();

    meta.insert(
        "io.modelcontextprotocol/protocolVersion".to_string(),
        json!(MODERN_VERSION),
    );
    meta.insert(
        "io.modelcontextprotocol/clientCapabilities".to_string(),
        json!({}),
    );
    meta.insert(
        "io.modelcontextprotocol/clientInfo".to_string(),
        json!({
            "name": "otto",
            "version": crate::client_version()
        }),
    );

    params_object.insert("_meta".to_string(), json!(meta));
    Value::Object(params_object)
}

/// Build the initialize request parameters for the legacy protocol version.
pub(crate) fn initialize_params() -> Value {
    json!({
        "protocolVersion": LEGACY_VERSION,
        "capabilities": {},
        "clientInfo": {
            "name": "otto",
            "version": crate::client_version()
        }
    })
}

/// Decode the initialize response to extract the server's protocolVersion.
pub(crate) fn decode_initialize(result: &Value) -> Result<String, String> {
    let initialize_object = result
        .as_object()
        .ok_or_else(|| "initialize result must be an object".to_string())?;

    let version = initialize_object
        .get("protocolVersion")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "missing or invalid protocolVersion".to_string())?;

    if version.is_empty() {
        Err("protocolVersion must not be empty".to_string())
    } else {
        Ok(version.to_string())
    }
}

/// Decode a tools/list response into a vector of ToolInfo and optional nextCursor.
/// Entries that fail to decode are skipped (not fatal); unknown fields are ignored.
pub(crate) fn decode_tools_list(result: &Value) -> Result<(Vec<ToolInfo>, Option<String>), String> {
    let tools_list_object = result
        .as_object()
        .ok_or_else(|| "tools/list result must be an object".to_string())?;

    let tools_array = tools_list_object
        .get("tools")
        .and_then(|v| v.as_array())
        .ok_or_else(|| "missing or invalid tools array".to_string())?;

    let mut tools = Vec::new();
    for tool_val in tools_array {
        if let Ok(tool) = serde_json::from_value::<ToolInfo>(tool_val.clone()) {
            tools.push(tool);
        }
        // Skip entries that fail to decode; not fatal
    }

    let next_cursor = tools_list_object
        .get("nextCursor")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string());

    Ok((tools, next_cursor))
}

/// Decodes a `tools/call` result. Blocks of an unknown type, or missing a
/// required field, are skipped. On a modern server a `resultType` other than
/// `"complete"` is an error.
pub(crate) fn decode_call_result(result: &Value, era: &Era) -> Result<CallOutcome, String> {
    let call_result_object = result
        .as_object()
        .ok_or_else(|| "call result must be an object".to_string())?;
    if *era == Era::Modern
        && let Some(result_type) = call_result_object.get("resultType").and_then(Value::as_str)
        && result_type != "complete"
    {
        return Err(format!("unsupported resultType {result_type}"));
    }
    let content = call_result_object
        .get("content")
        .and_then(Value::as_array)
        .map(|blocks| blocks.iter().filter_map(decode_block).collect())
        .unwrap_or_default();
    Ok(CallOutcome {
        content,
        structured_content: call_result_object.get("structuredContent").cloned(),
        is_error: call_result_object
            .get("isError")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    })
}

fn decode_block(block: &Value) -> Option<ContentBlock> {
    let string = |object: &Value, key: &str| object.get(key)?.as_str().map(str::to_owned);
    Some(match block.get("type")?.as_str()? {
        "text" => ContentBlock::Text {
            text: string(block, "text")?,
        },
        "image" => ContentBlock::Image {
            mime_type: string(block, "mimeType")?,
            data_len: string(block, "data")?.len(),
        },
        "audio" => ContentBlock::Audio {
            mime_type: string(block, "mimeType")?,
            data_len: string(block, "data")?.len(),
        },
        "resource_link" => ContentBlock::ResourceLink {
            uri: string(block, "uri")?,
            name: string(block, "name")?,
            title: string(block, "title"),
        },
        "resource" => {
            let resource = block.get("resource")?;
            ContentBlock::Resource {
                uri: string(resource, "uri")?,
                mime_type: string(resource, "mimeType"),
                text: string(resource, "text"),
                blob_len: string(resource, "blob").map_or(0, |blob| blob.len()),
            }
        }
        _ => return None,
    })
}

/// Check if an RpcError indicates the server does not support the modern protocol version.
pub(crate) fn supports_modern(error: &RpcError) -> bool {
    error.code == UNSUPPORTED_PROTOCOL_VERSION
        && error
            .data
            .as_ref()
            .and_then(|d| d.get("supported"))
            .and_then(|s| s.as_array())
            .map(|arr| arr.iter().any(|v| v.as_str() == Some(MODERN_VERSION)))
            .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serialization_has_expected_fields() {
        // (case, serialized message, fields that must equal, fields that must be absent)
        let cases = [
            (
                "request",
                serde_json::to_value(Request::new(1, "tools/list", json!({}))).unwrap(),
                vec![
                    ("jsonrpc", json!("2.0")),
                    ("id", json!(1)),
                    ("method", json!("tools/list")),
                ],
                vec![],
            ),
            (
                "notification with params",
                serde_json::to_value(Notification::new(
                    "notifications/cancelled",
                    json!({"requestId": 42}),
                ))
                .unwrap(),
                vec![
                    ("jsonrpc", json!("2.0")),
                    ("method", json!("notifications/cancelled")),
                    ("params", json!({"requestId": 42})),
                ],
                vec![],
            ),
            (
                "notification without params",
                serde_json::to_value(Notification::new("some_method", Value::Null)).unwrap(),
                vec![("method", json!("some_method"))],
                vec!["params"],
            ),
        ];
        for (case, value, present, absent) in cases {
            for (key, expected) in present {
                assert_eq!(value.get(key), Some(&expected), "{case}: field {key}");
            }
            for key in absent {
                assert!(
                    value.get(key).is_none(),
                    "{case}: field {key} must be absent"
                );
            }
        }
    }

    #[test]
    fn parse_incoming_yields_expected_variant() {
        let cases = [
            (
                "response with result",
                r#"{"jsonrpc":"2.0","id":42,"result":{"key":"value"}}"#,
                Incoming::Response {
                    id: json!(42),
                    result: json!({"key": "value"}),
                },
            ),
            (
                "notification",
                r#"{"jsonrpc":"2.0","method":"tools/list","params":{"cursor":null}}"#,
                Incoming::Notification {
                    method: "tools/list".to_string(),
                    params: json!({"cursor": null}),
                },
            ),
            (
                "request",
                r#"{"jsonrpc":"2.0","id":99,"method":"echo","params":{}}"#,
                Incoming::Request {
                    id: json!(99),
                    method: "echo".to_string(),
                    params: json!({}),
                },
            ),
        ];
        for (case, text, expected) in cases {
            let msg = parse_incoming(text).unwrap_or_else(|e| panic!("{case}: {e}"));
            assert_eq!(
                format!("{msg:?}"),
                format!("{expected:?}"),
                "{case}: parsed variant"
            );
        }

        let text =
            r#"{"jsonrpc":"2.0","id":"abc","error":{"code":-32600,"message":"Invalid Request"}}"#;
        match parse_incoming(text).unwrap() {
            Incoming::Error { id, error } => {
                assert_eq!(id, json!("abc"), "error response: id");
                assert_eq!(error.code, -32600, "error response: code");
                assert_eq!(error.message, "Invalid Request", "error response: message");
            }
            other => panic!("error response: expected Error, got {other:?}"),
        }
    }

    #[test]
    fn parse_incoming_rejects_invalid_messages() {
        let cases = [
            (
                "batch",
                r#"[{"jsonrpc":"2.0","id":1,"method":"foo","params":{}}]"#,
                "batch",
            ),
            ("missing jsonrpc", r#"{"id":1,"method":"foo"}"#, "jsonrpc"),
            (
                "both result and error",
                r#"{"jsonrpc":"2.0","id":1,"result":{},"error":{"code":-1,"message":"err"}}"#,
                "both result and error",
            ),
        ];
        for (case, text, needle) in cases {
            let err = parse_incoming(text).unwrap_err();
            assert!(
                err.contains(needle),
                "{case}: error {err:?} lacks {needle:?}"
            );
        }
    }

    #[test]
    fn test_modern_meta_merges_into_empty() {
        let result = modern_meta(Value::Null);
        let result_object = result.as_object().unwrap();
        let meta = result_object.get("_meta").unwrap().as_object().unwrap();
        assert_eq!(
            meta.get("io.modelcontextprotocol/protocolVersion").unwrap(),
            &json!(MODERN_VERSION)
        );
        assert!(meta.contains_key("io.modelcontextprotocol/clientInfo"));
    }

    #[test]
    fn test_modern_meta_merges_into_existing() {
        let input = json!({"_meta": {"existing": "value"}, "other": "data"});
        let result = modern_meta(input);
        let result_object = result.as_object().unwrap();
        let meta = result_object.get("_meta").unwrap().as_object().unwrap();
        assert_eq!(meta.get("existing").unwrap(), &json!("value"));
        assert_eq!(
            meta.get("io.modelcontextprotocol/protocolVersion").unwrap(),
            &json!(MODERN_VERSION)
        );
        assert_eq!(result_object.get("other").unwrap(), &json!("data"));
    }

    #[test]
    fn test_initialize_params() {
        let params = initialize_params();
        let params_object = params.as_object().unwrap();
        assert_eq!(
            params_object.get("protocolVersion").unwrap(),
            &json!(LEGACY_VERSION)
        );
        assert!(params_object.contains_key("capabilities"));
        let client_info = params_object
            .get("clientInfo")
            .unwrap()
            .as_object()
            .unwrap();
        assert_eq!(client_info.get("name").unwrap(), &json!("otto"));
    }

    #[test]
    fn decode_initialize_cases() {
        // (case, result, expected Ok version or Err substring)
        let cases = [
            (
                "success",
                json!({"protocolVersion": "2025-11-25"}),
                Ok("2025-11-25"),
            ),
            ("missing version", json!({}), Err("protocolVersion")),
            (
                "empty version",
                json!({"protocolVersion": ""}),
                Err("must not be empty"),
            ),
        ];
        for (case, result, expected) in cases {
            match (decode_initialize(&result), expected) {
                (Ok(version), Ok(want)) => assert_eq!(version, want, "{case}"),
                (Err(err), Err(needle)) => {
                    assert!(
                        err.contains(needle),
                        "{case}: error {err:?} lacks {needle:?}"
                    )
                }
                (got, want) => panic!("{case}: got {got:?}, want {want:?}"),
            }
        }
    }

    #[test]
    fn decode_tools_list_cases() {
        // (case, result, expected tool names, expected cursor)
        let cases = [
            (
                "success",
                json!({
                    "tools": [
                        {"name": "tool1", "description": "desc1"},
                        {"name": "tool2"}
                    ],
                    "nextCursor": "abc123"
                }),
                vec!["tool1", "tool2"],
                Some("abc123".to_string()),
            ),
            (
                "skips undecodable entries",
                json!({
                    "tools": [
                        {"name": "tool1"},
                        {"invalid": "entry"},
                        {"name": "tool2"}
                    ]
                }),
                vec!["tool1", "tool2"],
                None,
            ),
            (
                "empty cursor ignored",
                json!({"tools": [{"name": "t"}], "nextCursor": ""}),
                vec!["t"],
                None,
            ),
        ];
        for (case, result, names, cursor) in cases {
            let (tools, got_cursor) = decode_tools_list(&result).unwrap();
            let got: Vec<&str> = tools.iter().map(|t| t.name.as_str()).collect();
            assert_eq!(got, names, "{case}: tool names");
            assert_eq!(got_cursor, cursor, "{case}: cursor");
        }
    }

    #[test]
    fn decode_call_result_content_blocks() {
        let legacy = Era::Legacy("2025-11-25".to_string());
        let text = decode_call_result(
            &json!({"content": [{"type": "text", "text": "hello"}], "isError": false}),
            &legacy,
        )
        .unwrap();
        assert_eq!(text.content.len(), 1, "text: block count");
        assert!(
            matches!(text.content[0], ContentBlock::Text { .. }),
            "text: block kind"
        );

        let image = decode_call_result(
            &json!({"content": [{"type": "image", "data": "dGVzdA==", "mimeType": "image/png"}]}),
            &legacy,
        )
        .unwrap();
        assert_eq!(image.content.len(), 1, "image: block count");
        match &image.content[0] {
            ContentBlock::Image {
                mime_type,
                data_len,
            } => {
                assert_eq!(mime_type, "image/png", "image: mime_type");
                assert_eq!(*data_len, 8, "image: data_len");
            }
            other => panic!("image: expected Image, got {other:?}"),
        }

        let link = decode_call_result(
            &json!({"content": [
                {"type": "resource_link", "uri": "file:///test", "name": "file.txt", "title": "My File"}
            ]}),
            &legacy,
        )
        .unwrap();
        match &link.content[0] {
            ContentBlock::ResourceLink { uri, title, .. } => {
                assert_eq!(uri, "file:///test", "resource_link: uri");
                assert_eq!(title, &Some("My File".to_string()), "resource_link: title");
            }
            other => panic!("resource_link: expected ResourceLink, got {other:?}"),
        }

        let blob = decode_call_result(
            &json!({"content": [
                {"type": "resource", "resource": {"uri": "data:", "blob": "dGVzdGRhdGE="}}
            ]}),
            &legacy,
        )
        .unwrap();
        match &blob.content[0] {
            ContentBlock::Resource { blob_len, .. } => {
                assert_eq!(*blob_len, 12, "resource: blob_len")
            }
            other => panic!("resource: expected Resource, got {other:?}"),
        }

        let unknown = decode_call_result(
            &json!({"content": [
                {"type": "unknown_type", "data": "ignored"},
                {"type": "text", "text": "real"}
            ]}),
            &legacy,
        )
        .unwrap();
        assert_eq!(unknown.content.len(), 1, "unknown type skipped");

        let is_error = decode_call_result(
            &json!({"content": [{"type": "text", "text": "boom"}], "isError": true}),
            &legacy,
        )
        .unwrap();
        assert!(is_error.is_error, "isError: true propagates");
        assert!(!text.is_error, "isError: false propagates");

        let structured = decode_call_result(
            &json!({"content": [], "structuredContent": {"nested": {"data": true}}}),
            &legacy,
        )
        .unwrap();
        assert_eq!(
            structured.structured_content,
            Some(json!({"nested": {"data": true}})),
            "structured content"
        );
    }

    #[test]
    fn decode_call_result_modern_result_type() {
        let err = decode_call_result(
            &json!({"resultType": "progress", "content": []}),
            &Era::Modern,
        )
        .unwrap_err();
        assert!(
            err.contains("unsupported resultType"),
            "progress: error {err:?}"
        );

        let outcome = decode_call_result(
            &json!({"resultType": "complete", "content": []}),
            &Era::Modern,
        )
        .unwrap();
        assert_eq!(outcome.content.len(), 0, "complete: block count");
    }

    #[test]
    fn test_supports_modern_true() {
        let error = RpcError {
            code: UNSUPPORTED_PROTOCOL_VERSION,
            message: "not supported".to_string(),
            data: Some(json!({"supported": [MODERN_VERSION, "2025-11-25"]})),
        };
        assert!(supports_modern(&error));
    }

    #[test]
    fn test_supports_modern_false_wrong_code() {
        let error = RpcError {
            code: -32000,
            message: "other error".to_string(),
            data: Some(json!({"supported": [MODERN_VERSION]})),
        };
        assert!(!supports_modern(&error));
    }

    #[test]
    fn test_supports_modern_false_no_modern_in_list() {
        let error = RpcError {
            code: UNSUPPORTED_PROTOCOL_VERSION,
            message: "not supported".to_string(),
            data: Some(json!({"supported": ["2025-11-25"]})),
        };
        assert!(!supports_modern(&error));
    }
}
