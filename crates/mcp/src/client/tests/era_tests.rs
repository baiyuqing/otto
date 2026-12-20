//! Tests for `negotiate_era`'s legacy-rejection codes, `truncated`,
//! `era_params` as sent by `tools/list` and `tools/call`, and the
//! `Client::tools` and `ToolServer::name` accessors.

use std::sync::Mutex;
use std::sync::mpsc;

use super::*;
use crate::{ContentBlock, LEGACY_VERSION};

/// The protocol version the fake legacy server answers to `initialize`.
const SERVER_LEGACY_VERSION: &str = "2025-06-18";

/// Answers `server/discover` with `discover`, `initialize` with
/// [`SERVER_LEGACY_VERSION`], `tools/list` with `tools` and `tools/call`
/// with `call_result`. Records every request and notification it receives.
struct ScriptedTransport {
    discover: Result<Result<Value, RpcError>, CallError>,
    tools: Value,
    call_result: Value,
    sent: Arc<Mutex<Vec<Outbound>>>,
    notified: Arc<Mutex<Vec<Outbound>>>,
}

#[async_trait::async_trait]
impl Transport for ScriptedTransport {
    async fn request(
        &self,
        outbound: Outbound,
        _cancel: &CancellationToken,
    ) -> Result<Result<Value, RpcError>, CallError> {
        self.sent.lock().unwrap().push(outbound.clone());
        match outbound.method.as_str() {
            "server/discover" => self.discover.clone(),
            "initialize" => Ok(Ok(json!({"protocolVersion": SERVER_LEGACY_VERSION}))),
            "tools/list" => Ok(Ok(self.tools.clone())),
            "tools/call" => Ok(Ok(self.call_result.clone())),
            other => panic!("unexpected method {other}"),
        }
    }
    async fn notify(&self, outbound: Outbound) -> Result<(), CallError> {
        self.notified.lock().unwrap().push(outbound);
        Ok(())
    }
    async fn close(&self) {}
}

struct Recorded {
    sent: Arc<Mutex<Vec<Outbound>>>,
    notified: Arc<Mutex<Vec<Outbound>>>,
}

impl Recorded {
    fn methods(list: &Mutex<Vec<Outbound>>) -> Vec<String> {
        list.lock()
            .unwrap()
            .iter()
            .map(|outbound| outbound.method.clone())
            .collect()
    }

    fn sent(&self, method: &str) -> Outbound {
        self.sent
            .lock()
            .unwrap()
            .iter()
            .find(|outbound| outbound.method == method)
            .cloned()
            .unwrap_or_else(|| panic!("no {method} request was sent"))
    }
}

async fn connect_scripted(
    discover: Result<Result<Value, RpcError>, CallError>,
    tools: Value,
    call_result: Value,
) -> (Result<Client, CallError>, Recorded) {
    let recorded = Recorded {
        sent: Arc::new(Mutex::new(Vec::new())),
        notified: Arc::new(Mutex::new(Vec::new())),
    };
    let transport = ScriptedTransport {
        discover,
        tools,
        call_result,
        sent: recorded.sent.clone(),
        notified: recorded.notified.clone(),
    };
    let result = Client::connect(
        "srv".to_string(),
        Box::new(transport),
        Duration::from_secs(5),
        Duration::from_secs(5),
        &CancellationToken::new(),
    )
    .await;
    (result, recorded)
}

fn rpc_error(
    code: i64,
    message: &str,
    data: Option<Value>,
) -> Result<Result<Value, RpcError>, CallError> {
    Ok(Err(RpcError {
        code,
        message: message.to_string(),
        data,
    }))
}

fn connect_error(result: Result<Client, CallError>) -> CallError {
    match result {
        Ok(_) => panic!("expected connect to fail"),
        Err(error) => error,
    }
}

/// The `_meta` object the modern era adds to every request. Without a
/// `set_client_version` call the client reports this crate's package version.
fn modern_meta_object() -> Value {
    json!({
        "io.modelcontextprotocol/protocolVersion": MODERN_VERSION,
        "io.modelcontextprotocol/clientCapabilities": {},
        "io.modelcontextprotocol/clientInfo": {
            "name": "otto",
            "version": env!("CARGO_PKG_VERSION"),
        },
    })
}

#[tokio::test]
async fn recognized_discover_rejections_fall_back_to_the_initialize_handshake() {
    // JSON-RPC 2.0 "Method not found" (-32601), "Invalid params" (-32602),
    // and MCP "unsupported protocol version" (-32020) without the modern
    // version in `data.supported`.
    let cases = [
        (
            "method not found",
            rpc_error(-32601, "no such method", None),
        ),
        ("invalid params", rpc_error(-32602, "bad params", None)),
        (
            "unsupported version, modern not listed",
            rpc_error(
                -32020,
                "unsupported",
                Some(json!({"supported": [LEGACY_VERSION]})),
            ),
        ),
        (
            "unsupported version, no data",
            rpc_error(-32020, "unsupported", None),
        ),
    ];
    for (label, discover) in cases {
        let (result, recorded) = connect_scripted(discover, json!({"tools": []}), json!({})).await;
        let client = result.unwrap_or_else(|error| panic!("{label}: connect failed: {error:?}"));
        assert_eq!(
            client.era(),
            &Era::Legacy(SERVER_LEGACY_VERSION.to_string()),
            "{label}"
        );
        assert_eq!(
            Recorded::methods(&recorded.sent),
            vec!["server/discover", "initialize", "tools/list"],
            "{label}"
        );
        assert_eq!(
            Recorded::methods(&recorded.notified),
            vec!["notifications/initialized"],
            "{label}"
        );
    }
}

#[tokio::test]
async fn unrecognized_discover_rejections_are_transport_failures() {
    let cases = [
        (
            rpc_error(
                -32020,
                "unsupported",
                Some(json!({"supported": [MODERN_VERSION]})),
            ),
            "server/discover failed: -32020 unsupported",
        ),
        (
            rpc_error(-32000, "nope", None),
            "server/discover failed: -32000 nope",
        ),
        (
            Err(CallError::Transport("child exited".to_string())),
            "server/discover failed: child exited",
        ),
    ];
    for (discover, expected) in cases {
        let (result, recorded) = connect_scripted(discover, json!({"tools": []}), json!({})).await;
        assert_eq!(
            connect_error(result),
            CallError::Transport(expected.to_string())
        );
        assert_eq!(Recorded::methods(&recorded.sent), vec!["server/discover"]);
    }
}

#[tokio::test]
async fn a_discover_failure_keeps_200_bytes_of_the_error_text() {
    let (result, _) = connect_scripted(
        rpc_error(-1, &"m".repeat(300), None),
        json!({"tools": []}),
        json!({}),
    )
    .await;
    assert_eq!(
        connect_error(result),
        CallError::Transport(format!("server/discover failed: -1 {}", "m".repeat(200)))
    );

    let (result, _) = connect_scripted(
        Err(CallError::Transport("t".repeat(300))),
        json!({"tools": []}),
        json!({}),
    )
    .await;
    assert_eq!(
        connect_error(result),
        CallError::Transport(format!("server/discover failed: {}", "t".repeat(200)))
    );
}

#[test]
fn truncated_cuts_at_most_max_bytes_on_a_char_boundary() {
    // `truncated` runs on its own thread so that a non-terminating cut loop
    // fails this test after 10 s instead of hanging the test binary.
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        // "é" is 2 bytes; after a leading "a" every "é" starts at an odd
        // byte offset, so an even cut lands inside a character.
        let accented = format!("a{}", "é".repeat(300));
        let results = vec![
            truncated("short", 200).to_string(),
            truncated(&"x".repeat(200), 200).to_string(),
            truncated(&accented, 200).to_string(),
            truncated("€", 2).to_string(),
        ];
        let _ = sender.send(results);
    });
    let results = receiver
        .recv_timeout(Duration::from_secs(10))
        .expect("truncated returned within 10 s");
    assert_eq!(
        results,
        vec![
            "short".to_string(),
            "x".repeat(200),
            format!("a{}", "é".repeat(99)),
            String::new(),
        ]
    );
}

#[tokio::test]
async fn a_connected_client_reports_its_name_and_every_listed_tool() {
    let tools = json!({"tools": [
        {"name": "echo", "description": "Echoes input", "inputSchema": {"type": "object"}},
        {"name": "list.issues", "title": "List issues"},
    ]});
    let (result, _) = connect_scripted(modern_discover_ok(), tools, json!({})).await;
    let client = result.expect("connect");
    assert_eq!(client.era(), &Era::Modern);
    assert_eq!(ToolServer::name(&client), "srv");
    assert_eq!(
        client.tools(),
        &[
            ToolInfo {
                name: "echo".to_string(),
                title: None,
                description: Some("Echoes input".to_string()),
                input_schema: Some(json!({"type": "object"})),
            },
            ToolInfo {
                name: "list.issues".to_string(),
                title: Some("List issues".to_string()),
                description: None,
                input_schema: None,
            },
        ]
    );
}

#[tokio::test]
async fn modern_requests_carry_meta_and_decode_an_audio_block() {
    let call_result = json!({"content": [
        {"type": "audio", "mimeType": "audio/wav", "data": "UklGRg=="}
    ]});
    let (result, recorded) =
        connect_scripted(modern_discover_ok(), json!({"tools": []}), call_result).await;
    let client = result.expect("connect");

    let outcome = client
        .call("echo", json!({"x": 1}), &CancellationToken::new())
        .await
        .expect("call");
    assert_eq!(
        outcome,
        CallOutcome {
            content: vec![ContentBlock::Audio {
                mime_type: "audio/wav".to_string(),
                data_len: 8,
            }],
            structured_content: None,
            is_error: false,
        }
    );

    assert_eq!(
        recorded.sent("tools/list"),
        Outbound {
            method: "tools/list".to_string(),
            params: json!({"_meta": modern_meta_object()}),
            era: Some(Era::Modern),
        }
    );
    assert_eq!(
        recorded.sent("tools/call"),
        Outbound {
            method: "tools/call".to_string(),
            params: json!({
                "name": "echo",
                "arguments": {"x": 1},
                "_meta": modern_meta_object(),
            }),
            era: Some(Era::Modern),
        }
    );
}

#[tokio::test]
async fn legacy_requests_carry_their_params_unchanged() {
    let (result, recorded) = connect_scripted(
        rpc_error(-32601, "no such method", None),
        json!({"tools": []}),
        json!({"content": [{"type": "text", "text": "ok"}]}),
    )
    .await;
    let client = result.expect("connect");
    let legacy = Era::Legacy(SERVER_LEGACY_VERSION.to_string());

    let outcome = client
        .call("echo", json!({"x": 1}), &CancellationToken::new())
        .await
        .expect("call");
    assert_eq!(
        outcome.content,
        vec![ContentBlock::Text {
            text: "ok".to_string()
        }]
    );
    assert_eq!(
        recorded.sent("tools/list"),
        Outbound {
            method: "tools/list".to_string(),
            params: json!({}),
            era: Some(legacy.clone()),
        }
    );
    assert_eq!(
        recorded.sent("tools/call"),
        Outbound {
            method: "tools/call".to_string(),
            params: json!({"name": "echo", "arguments": {"x": 1}}),
            era: Some(legacy),
        }
    );
}
