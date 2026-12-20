//! Tests for `truncate_on_char_boundary`, `McpTool::remote_name` and the
//! deduplication in `McpTool::effective_secrets`.

use std::sync::mpsc;
use std::time::Duration;

use super::*;

/// Runs `work` on its own thread so that a non-terminating loop fails the
/// test after 10 s instead of hanging the test binary.
fn within_10s<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = sender.send(work());
    });
    receiver
        .recv_timeout(Duration::from_secs(10))
        .expect("work returned within 10 s")
}

#[test]
fn truncate_on_char_boundary_backs_off_to_the_previous_char_start() {
    // "€" is 3 bytes, at offsets 1..4 of "a€b".
    let results = within_10s(|| {
        vec![
            truncate_on_char_boundary("abc", 3),
            truncate_on_char_boundary("abcd", 2),
            truncate_on_char_boundary("a€b", 2),
            truncate_on_char_boundary("a€b", 3),
            truncate_on_char_boundary("a€b", 4),
            truncate_on_char_boundary("€", 1),
        ]
    });
    assert_eq!(results, vec!["abc", "ab", "a", "a", "a€", ""]);
}

#[test]
fn a_description_cut_inside_a_char_drops_that_char() {
    // "[s] " is 4 bytes, so the "€" occupies bytes 1023..1026 and the
    // 1024-byte cut lands inside it.
    let description = within_10s(|| {
        let server = FakeServer::new("s", ok(CallOutcome::default()));
        let mut long = info("t");
        long.description = Some(format!("{}\u{20ac}{}", "a".repeat(1019), "b".repeat(10)));
        tool(server, &long, 1024).definition().description
    });
    assert_eq!(description, format!("[s] {}", "a".repeat(1019)));
}

#[test]
fn remote_name_is_the_advertised_name_before_prefixing() {
    let server = FakeServer::new("s", ok(CallOutcome::default()));
    let tool = tool(server, &info("list.issues"), 1024);
    assert_eq!(tool.remote_name(), "list.issues");
    assert_eq!(tool.definition().name, "mcp__s__list_issues");
}

#[tokio::test]
async fn a_bearer_token_equal_to_a_configured_secret_is_counted_once() {
    // Two 6000-byte secrets total 12000 bytes, within the 16 KiB exact
    // redaction capability (`otto_redact::safetext::MAX_DYNAMIC_BYTES`).
    // Counting the configured secret a second time would reach 18000 bytes,
    // disable the combined redaction and leave the bearer-only token visible.
    let configured = format!("cfg-{}", "x".repeat(5996));
    let rotated = format!("tok-{}", "y".repeat(5996));
    let server = FakeServer::new("s", ok(text_outcome(&format!("{configured} {rotated}"))));
    let bearer: Arc<dyn BearerSource> = Arc::new(FakeBearer {
        secrets: vec![configured.clone(), rotated.clone(), String::new()],
    });
    let (mut tools, warnings) = tools_for(
        server,
        std::slice::from_ref(&info("t")),
        64 * 1024,
        vec![configured],
        Some(bearer),
    );
    assert!(warnings.is_empty(), "{warnings:?}");
    let tool = tools.pop().expect("one tool built");
    let result = run(&tool, "{}").await;
    assert_eq!(result.content, "\u{e000} \u{e000}");
    assert!(!result.is_error);
}
