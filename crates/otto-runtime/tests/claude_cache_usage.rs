//! Cached Claude requests keep the transcript prefix, and the usage store
//! records the cache writes and hits the provider reports. The provider client is
//! in `otto-provider` and the usage store is in `otto-runtime`, so the test sits here.

use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use otto_config::endpoint::TrustedEndpoint;
use otto_core::model::{Block, Message, Role, ToolDefinition, Usage};
use otto_core::provider::{Provider, Request};
use otto_faults::http;
use otto_provider::claude::Client;
use otto_runtime::usage::{Collector, Context, Store};
use tokio_util::sync::CancellationToken;

fn request() -> Request {
    Request {
        model: "fixture-claude".into(),
        messages: vec![Message {
            role: Role::User,
            blocks: vec![Block::text("hello")],
            ..Message::default()
        }],
        ..Request::default()
    }
}

fn response(status: u16, body: &str) -> Vec<u8> {
    format!(
        "HTTP/1.1 {status} Fixture\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .into_bytes()
}

const STREAM: &str = concat!(
    "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_fixture\",\"role\":\"assistant\",\"content\":[],\"usage\":{\"input_tokens\":2,\"output_tokens\":0}}}\n\n",
    "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
    "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"hello\"}}\n\n",
    "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
    "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":1}}\n\n",
    "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n"
);

fn trusted_test_client(
    base_url: &str,
    api_key: &str,
    api_version: &str,
    workspace_id: &str,
) -> Client {
    let origin = url::Url::parse(base_url)
        .map(|url| url.origin().ascii_serialization())
        .unwrap_or_default();
    match TrustedEndpoint::authorize(
        base_url,
        "claude",
        std::slice::from_ref(&origin),
        std::slice::from_ref(&origin),
    ) {
        Ok(endpoint) => Client::new_trusted(&endpoint, api_key, api_version, workspace_id),
        Err(_) => Client::new(base_url, api_key, api_version, workspace_id),
    }
}

#[tokio::test]
async fn cached_requests_preserve_the_transcript_and_record_writes_then_hits() {
    let calls = Arc::new(AtomicUsize::new(0));
    let observed = calls.clone();
    let server=http::spawn(move |incoming| {
        let body:serde_json::Value=serde_json::from_str(&incoming.body).unwrap();
        let control=serde_json::json!({"type":"ephemeral"});
        assert!(body.get("cache_control").is_none());
        assert_eq!(body["system"][0]["text"],"stable system");
        assert_eq!(body["system"][0]["cache_control"],control);
        assert!(body["tools"][0].get("cache_control").is_none());
        assert_eq!(body["messages"][0]["content"][0]["text"],"hello");
        assert_eq!(body["messages"][0]["content"][0]["cache_control"],control);
        let first=observed.fetch_add(1,Ordering::SeqCst)==0;
        let usage=serde_json::json!({"input_tokens":2,"output_tokens":0,
            "cache_creation_input_tokens":if first {100} else {0},
            "cache_read_input_tokens":if first {0} else {100},
            "cache_creation":{"ephemeral_5m_input_tokens":if first {100} else {0},"ephemeral_1h_input_tokens":0}});
        let body=STREAM.replace(r#"{"input_tokens":2,"output_tokens":0}"#,&usage.to_string());
        response(200,&body)
    }).await;
    let client = trusted_test_client(&server.url, "fixture-key", "2026-10-21", "");
    let mut request = request();
    request.system_prompt = "stable system".into();
    request.tools = vec![ToolDefinition {
        name: "lookup".into(),
        ..Default::default()
    }];
    let directory = tempfile::tempdir().unwrap();
    let filename = directory.path().join("usage.db");
    let store = Arc::new(Store::open(&filename).unwrap());
    let collector = Collector::new(
        store.clone(),
        Context {
            session_id: "cached-session".into(),
            provider: "claude".into(),
            ..Default::default()
        },
    );
    for (index, expected_read, expected_write) in [(0, 0, 100), (1, 100, 0)] {
        let settled = client
            .complete(&request, &mut |_| {}, &CancellationToken::new())
            .await;
        assert_eq!(settled.attempts, 1);
        let result = settled.result.unwrap();
        assert_eq!(result.message.text(), "hello");
        assert!(result.cached_input_tokens_present);
        let usage = result.usage().unwrap();
        assert_eq!(
            usage,
            Usage {
                input_tokens: 102,
                output_tokens: 1,
                cached_input_tokens: expected_read,
                cache_write_input_tokens: Some(expected_write),
                cache_write_1h_input_tokens: Some(0)
            }
        );
        collector
            .record(&otto_agent::Event::ProviderUsage {
                usage,
                present: true,
                cached_input_tokens_present: result.cached_input_tokens_present,
            })
            .unwrap();
        assert_eq!(
            store.summary(Some("cached-session")).unwrap().usage_events,
            index + 1
        );
    }
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    drop(collector);
    drop(store);
    let reopened = Store::open(&filename).unwrap();
    let summary = reopened.summary(Some("cached-session")).unwrap();
    assert_eq!(summary.input_tokens, 204);
    assert_eq!(summary.cached_input_tokens, Some(100));
    assert_eq!(summary.cache_write_input_tokens, Some(100));
    assert_eq!(summary.cache_write_1h_input_tokens, Some(0));
    assert_eq!(summary.cache_hit_rate, Some(100.0 / 204.0));
    let daily = reopened.daily(1, Some("cached-session")).unwrap();
    assert_eq!(daily.summary, summary);
    assert_eq!(daily.daily[0].cache_write_input_tokens, Some(100));
}
