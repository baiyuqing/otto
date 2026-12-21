//! Status mapping, body caps, SSE id matching and 400 fallback rules of
//! `HttpTransport::request` and `HttpTransport::notify`.

use super::*;

fn probe_outbound() -> Outbound {
    Outbound {
        method: "tools/list".to_string(),
        params: json!({}),
        era: None,
    }
}

fn transport_for(server: &testserver::Server) -> HttpTransport {
    HttpTransport::new(server.url.clone(), vec![], None, Duration::from_secs(5)).unwrap()
}

async fn request_error(response: String) -> CallError {
    let server = testserver::spawn(move |_req| response.clone()).await;
    let outbound = modern_outbound("tools/list", json!({}));
    transport_for(&server)
        .request(outbound, &CancellationToken::new())
        .await
        .unwrap_err()
}

async fn notify_result(response: String) -> Result<(), CallError> {
    let server = testserver::spawn(move |_req| response.clone()).await;
    let outbound = modern_outbound("notifications/initialized", Value::Null);
    transport_for(&server).notify(outbound).await
}

async fn request_with(outbound: Outbound, response: String) -> Result<Value, RpcError> {
    let server = testserver::spawn(move |_req| response.clone()).await;
    transport_for(&server)
        .request(outbound, &CancellationToken::new())
        .await
        .unwrap()
}

async fn request_call_error(outbound: Outbound, response: String) -> CallError {
    let server = testserver::spawn(move |_req| response.clone()).await;
    transport_for(&server)
        .request(outbound, &CancellationToken::new())
        .await
        .unwrap_err()
}

fn transport_error(message: &str) -> CallError {
    CallError::Transport(message.to_string())
}

#[tokio::test]
async fn request_maps_each_status_class_to_its_exact_message() {
    assert_eq!(
        request_error(testserver::status_response(500, "")).await,
        transport_error("500 server error")
    );
    assert_eq!(
        request_error(testserver::status_response(503, "")).await,
        transport_error("503 server error")
    );
    assert_eq!(
        request_error(testserver::redirect_response(302, "http://127.0.0.1:1/x")).await,
        transport_error("302 redirect not followed")
    );
    assert_eq!(
        request_error(testserver::redirect_response(307, "http://127.0.0.1:1/x")).await,
        transport_error("307 redirect not followed")
    );
    assert_eq!(
        request_error(testserver::status_response(409, "")).await,
        transport_error("unexpected status 409")
    );
}

#[tokio::test]
async fn notify_accepts_200_and_204() {
    assert_eq!(
        notify_result(testserver::status_response(200, "")).await,
        Ok(())
    );
    assert_eq!(
        notify_result("HTTP/1.1 204 X\r\nConnection: close\r\n\r\n".to_string()).await,
        Ok(())
    );
}

#[tokio::test]
async fn notify_maps_each_failing_status_class_to_its_exact_message() {
    assert_eq!(
        notify_result(testserver::status_response(500, "")).await,
        Err(transport_error("500 server error"))
    );
    assert_eq!(
        notify_result(testserver::redirect_response(302, "http://127.0.0.1:1/x")).await,
        Err(transport_error("302 redirect not followed"))
    );
    assert_eq!(
        notify_result(testserver::status_response(409, "")).await,
        Err(transport_error("unexpected status 409"))
    );
}

#[tokio::test]
async fn each_request_carries_the_next_json_rpc_id() {
    let server = testserver::spawn(|req| {
        let id = serde_json::from_str::<Value>(&req.body).unwrap()["id"].clone();
        testserver::json_response(&json!({"jsonrpc": "2.0", "id": id, "result": {}}).to_string())
    })
    .await;
    let transport = transport_for(&server);
    let cancel = CancellationToken::new();
    for _ in 0..3 {
        let outbound = modern_outbound("tools/list", json!({}));
        transport.request(outbound, &cancel).await.unwrap().unwrap();
    }
    let ids: Vec<Value> = server
        .requests()
        .iter()
        .map(|req| serde_json::from_str::<Value>(&req.body).unwrap()["id"].clone())
        .collect();
    assert_eq!(ids, vec![json!(1), json!(2), json!(3)]);
}

#[tokio::test]
async fn json_error_body_on_200_is_returned_as_rpc_error() {
    let body = r#"{"jsonrpc":"2.0","id":1,"error":{"code":-32601,"message":"no such method"}}"#;
    let result = request_with(
        modern_outbound("tools/list", json!({})),
        testserver::json_response(body),
    )
    .await;
    assert_eq!(
        result,
        Err(RpcError {
            code: jsonrpc::METHOD_NOT_FOUND,
            message: "no such method".to_string(),
            data: None,
        })
    );
}

#[tokio::test]
async fn json_body_exactly_at_cap_is_accepted() {
    let body = r#"{"jsonrpc":"2.0","id":1,"result":{"ok":true}}"#;
    let server = testserver::spawn(move |_req| testserver::json_response(body)).await;
    let transport = transport_for(&server).with_max_body_bytes(body.len());
    let outbound = modern_outbound("tools/list", json!({}));
    let result = transport
        .request(outbound, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(result, Ok(json!({"ok": true})));
}

#[tokio::test]
async fn sse_stream_exactly_at_cap_is_accepted() {
    let body = "data: {\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"ok\":true}}\n\n";
    let server = testserver::spawn(move |_req| testserver::sse_response(body)).await;
    let transport = transport_for(&server).with_max_body_bytes(body.len());
    let outbound = modern_outbound("tools/list", json!({}));
    let result = transport
        .request(outbound, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(result, Ok(json!({"ok": true})));
}

/// 2 MiB: above both 1 MiB + 16 bytes and 17 KiB, below the documented
/// 16 MiB caps on a whole body and on one SSE event.
const TWO_MIB: usize = 2 * 1024 * 1024;

#[tokio::test]
async fn json_body_of_two_mib_is_under_the_default_cap() {
    let pad = "x".repeat(TWO_MIB);
    let body = json!({"jsonrpc": "2.0", "id": 1, "result": {"pad": pad}}).to_string();
    let result = request_with(
        modern_outbound("tools/list", json!({})),
        testserver::json_response(&body),
    )
    .await;
    assert_eq!(result, Ok(json!({"pad": pad})));
}

#[tokio::test]
async fn sse_event_of_two_mib_is_under_the_default_caps() {
    let pad = "x".repeat(TWO_MIB);
    let event = json!({"jsonrpc": "2.0", "id": 1, "result": {"pad": pad}}).to_string();
    let result = request_with(
        modern_outbound("tools/list", json!({})),
        testserver::sse_response(&format!("data: {event}\n\n")),
    )
    .await;
    assert_eq!(result, Ok(json!({"pad": pad})));
}

#[tokio::test]
async fn sse_error_for_another_id_is_skipped() {
    let body = concat!(
        "data: {\"jsonrpc\":\"2.0\",\"id\":999,\"error\":{\"code\":-32601,\"message\":\"other\"}}\n\n",
        "data: {\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"ok\":true}}\n\n",
    );
    let result = request_with(
        modern_outbound("tools/list", json!({})),
        testserver::sse_response(body),
    )
    .await;
    assert_eq!(result, Ok(json!({"ok": true})));
}

#[tokio::test]
async fn sse_error_for_the_request_id_is_returned_as_rpc_error() {
    let body = "data: {\"jsonrpc\":\"2.0\",\"id\":1,\"error\":{\"code\":-32602,\"message\":\"bad args\"}}\n\n";
    let result = request_with(
        modern_outbound("tools/list", json!({})),
        testserver::sse_response(body),
    )
    .await;
    assert_eq!(
        result,
        Err(RpcError {
            code: jsonrpc::INVALID_PARAMS,
            message: "bad args".to_string(),
            data: None,
        })
    );
}

fn bad_request_body(code: i64) -> String {
    let body = json!({"jsonrpc": "2.0", "id": 1, "error": {"code": code, "message": "rejected"}});
    testserver::status_response(400, &body.to_string())
}

fn rejected(code: i64) -> RpcError {
    RpcError {
        code,
        message: "rejected".to_string(),
        data: None,
    }
}

#[tokio::test]
async fn non_probe_400_with_unsupported_version_is_rpc_error() {
    let code = jsonrpc::UNSUPPORTED_PROTOCOL_VERSION;
    let outbound = modern_outbound("tools/list", json!({}));
    let result = request_with(outbound, bad_request_body(code)).await;
    assert_eq!(result, Err(rejected(code)));
}

#[tokio::test]
async fn non_probe_400_with_invalid_params_is_rpc_error() {
    let code = jsonrpc::INVALID_PARAMS;
    let outbound = modern_outbound("tools/list", json!({}));
    let result = request_with(outbound, bad_request_body(code)).await;
    assert_eq!(result, Err(rejected(code)));
}

#[tokio::test]
async fn non_probe_400_with_another_error_code_is_transport_error() {
    let outbound = modern_outbound("tools/list", json!({}));
    let error = request_call_error(outbound, bad_request_body(-32600)).await;
    assert_eq!(error, transport_error("400 bad request"));
}

#[tokio::test]
async fn non_probe_400_without_body_is_transport_error() {
    let outbound = modern_outbound("tools/list", json!({}));
    let error = request_call_error(outbound, testserver::status_response(400, "")).await;
    assert_eq!(error, transport_error("400 bad request"));
}

#[tokio::test]
async fn probe_400_with_any_error_code_is_rpc_error() {
    let result = request_with(probe_outbound(), bad_request_body(-32600)).await;
    assert_eq!(result, Err(rejected(-32600)));
}

#[tokio::test]
async fn reqwest_classification_preserves_the_response_body_diagnostic() {
    let server = testserver::spawn(
        |_| "HTTP/1.1 200 OK\r\nContent-Length: 100\r\nConnection: close\r\n\r\nshort",
    )
    .await;
    let response = otto_http_transport::tls_provider::http_client_builder()
        .timeout(Duration::from_secs(5))
        .build()
        .expect("build loopback client")
        .get(&server.url)
        .send()
        .await
        .expect("response headers arrive");
    let error = response
        .bytes()
        .await
        .expect_err("response body is truncated");
    assert_eq!(
        classify_reqwest_error(error),
        transport_error("response body error")
    );
}

#[tokio::test]
async fn probe_400_with_a_truncated_body_falls_back_to_sentinel() {
    // Content-Length promises 100 bytes; the connection closes after 9, so
    // the body read fails with an error other than the size cap.
    let response = "HTTP/1.1 400 X\r\nContent-Type: application/json\r\nContent-Length: 100\r\nConnection: close\r\n\r\n{\"jsonrpc"
        .to_string();
    let result = request_with(probe_outbound(), response).await;
    assert_eq!(
        result,
        Err(RpcError {
            code: jsonrpc::INVALID_PARAMS,
            message: "400 bad request".to_string(),
            data: None,
        })
    );
}
