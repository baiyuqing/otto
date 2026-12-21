//! Tests of the stdio transport against `/bin/sh` scripts started as the
//! child server, and of the line and tail helpers on in-memory input.
//!
//! Every script gets `PATH=/usr/bin:/bin` because the child environment is
//! exactly what the caller passes. Every wait is bounded by `LIMIT`.

use super::*;

/// Upper bound for any single await on the transport in these tests.
const LIMIT: Duration = Duration::from_secs(20);
/// Grace window for tests whose child ignores SIGTERM.
const SHORT_GRACE: Duration = Duration::from_millis(300);

fn path_env() -> Vec<(String, String)> {
    vec![("PATH".to_string(), "/usr/bin:/bin".to_string())]
}

// Fixture scripts loop at most 120 s instead of forever: they ignore SIGTERM
// and sit in their own process group, so a test run killed before `close`
// would otherwise leave them running.
async fn spawn_script(script: &str, grace: Duration) -> StdioTransport {
    let args = vec!["-c".to_string(), script.to_string()];
    StdioTransport::spawn_with_grace("/bin/sh", &args, &path_env(), Path::new("."), grace)
        .await
        .expect("spawn /bin/sh test server")
}

fn outbound(method: &str, params: Value) -> Outbound {
    Outbound {
        method: method.to_string(),
        params,
        era: None,
    }
}

async fn bounded<F: std::future::Future>(future: F) -> F::Output {
    tokio::time::timeout(LIMIT, future)
        .await
        .expect("operation finished within the test limit")
}

/// Parses each non-empty stderr line as one JSON value.
fn stderr_json_lines(transport: &StdioTransport) -> Vec<Value> {
    transport
        .stderr_tail()
        .lines()
        .filter(|line| !line.is_empty())
        .map(|line| serde_json::from_str(line).expect("stderr line is JSON"))
        .collect()
}

async fn read_all_lines(
    data: &[u8],
    capacity: usize,
    cap: usize,
) -> Vec<std::io::Result<Option<Vec<u8>>>> {
    let mut reader = tokio::io::BufReader::with_capacity(capacity, data);
    let mut results = Vec::new();
    // Each line consumes at least one input byte, even for an empty line.
    for _ in 0..=data.len() {
        let result = read_line_capped(&mut reader, cap).await;
        let stop = !matches!(result, Ok(Some(_)));
        results.push(result);
        if stop {
            return results;
        }
    }
    panic!("line reader returned more lines than input bytes without reaching EOF");
}

fn lines_of(results: Vec<std::io::Result<Option<Vec<u8>>>>) -> Vec<Option<Vec<u8>>> {
    results
        .into_iter()
        .map(|result| result.expect("no read error"))
        .collect()
}

#[tokio::test]
async fn read_line_capped_splits_on_newline_and_strips_one_carriage_return() {
    // Default buffer: each fill_buf sees the whole remaining input.
    let lines = lines_of(read_all_lines(b"ab\ncd\r\n\nlast", 8 * 1024, 64).await);
    assert_eq!(
        lines,
        vec![
            Some(b"ab".to_vec()),
            Some(b"cd".to_vec()),
            Some(Vec::new()),
            Some(b"last".to_vec()),
            None,
        ]
    );
}

#[tokio::test]
async fn read_line_capped_keeps_a_carriage_return_that_is_not_last() {
    let lines = lines_of(read_all_lines(b"a\rb\n", 8 * 1024, 64).await);
    assert_eq!(lines, vec![Some(b"a\rb".to_vec()), None]);
}

#[tokio::test]
async fn read_line_capped_joins_a_line_split_across_reads() {
    // A 3-byte buffer forces the line to arrive in several partial reads.
    let lines = lines_of(read_all_lines(b"abcdefg\nxy\n", 3, 64).await);
    assert_eq!(
        lines,
        vec![Some(b"abcdefg".to_vec()), Some(b"xy".to_vec()), None]
    );
}

#[tokio::test]
async fn read_line_capped_returns_none_on_empty_input() {
    let lines = lines_of(read_all_lines(b"", 8 * 1024, 64).await);
    assert_eq!(lines, vec![None]);
}

#[tokio::test]
async fn read_line_capped_accepts_exactly_cap_bytes_without_a_newline() {
    // The first read holds 4 bytes and no newline: 4 bytes is not over a
    // cap of 4, so reading continues and the newline arrives in the next read.
    let lines = lines_of(read_all_lines(b"abcd\n", 4, 4).await);
    assert_eq!(lines, vec![Some(b"abcd".to_vec()), None]);
}

#[tokio::test]
async fn read_line_capped_accepts_a_partial_read_under_the_cap() {
    // Reads of 2 bytes stay under a cap of 4 until the newline is seen.
    let lines = lines_of(read_all_lines(b"abc\n", 2, 4).await);
    assert_eq!(lines, vec![Some(b"abc".to_vec()), None]);
}

#[tokio::test]
async fn read_line_capped_fails_once_more_than_cap_bytes_lack_a_newline() {
    let mut results = read_all_lines(b"abcdefgh\n", 4, 4).await;
    assert_eq!(results.len(), 1, "the first line fails");
    let error = results.remove(0).expect_err("line over the cap fails");
    assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
    assert_eq!(error.to_string(), "mcp server line exceeds 4 bytes");
}

#[test]
fn last_bytes_returns_short_text_unchanged() {
    assert_eq!(last_bytes("boom", 4), "boom");
    assert_eq!(last_bytes("boom", 10), "boom");
    assert_eq!(last_bytes("", 3), "");
}

#[test]
fn last_bytes_keeps_the_last_max_bytes() {
    assert_eq!(last_bytes("abcdef", 2), "ef");
    assert_eq!(last_bytes("abcdef", 5), "bcdef");
}

#[test]
fn last_bytes_cuts_forward_to_a_char_boundary() {
    // "éa" is 3 bytes; the last 2 bytes start inside 'é', so the cut moves
    // forward to the next boundary and keeps 1 byte.
    assert_eq!(last_bytes("éa", 2), "a");
    assert_eq!(last_bytes("aé", 2), "é");
}

#[tokio::test]
async fn request_round_trips_a_response_line_larger_than_one_mebibyte() {
    // The server echoes the request line to stderr and answers with a
    // 2,000,000-byte line, under the 16 MiB line limit.
    let script = r#"read -r line
printf '%s\n' "$line" >&2
pad=$(head -c 2000000 /dev/zero | tr '\0' a)
printf '{"jsonrpc":"2.0","id":1,"result":{"pad":"%s"}}\n' "$pad"
i=0; while [ $i -lt 120 ]; do sleep 1; i=$((i+1)); done"#;
    let transport = spawn_script(script, SHORT_GRACE).await;
    assert!(transport.timeout_stops_server());

    let cancel = CancellationToken::new();
    let result =
        bounded(transport.request(outbound("tools/list", json!({"cursor": "c1"})), &cancel)).await;
    assert_eq!(result, Ok(Ok(json!({"pad": "a".repeat(2_000_000)}))));

    bounded(transport.close()).await;
    assert_eq!(
        stderr_json_lines(&transport),
        vec![
            json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {"cursor": "c1"}})
        ]
    );
}

#[tokio::test]
async fn request_returns_the_server_json_rpc_error() {
    let script = r#"read -r line
printf '%s\n' '{"jsonrpc":"2.0","id":1,"error":{"code":-32602,"message":"bad arguments"}}'
i=0; while [ $i -lt 120 ]; do sleep 1; i=$((i+1)); done"#;
    let transport = spawn_script(script, SHORT_GRACE).await;
    let cancel = CancellationToken::new();
    let result = bounded(transport.request(outbound("tools/call", json!({})), &cancel)).await;
    assert_eq!(
        result,
        Ok(Err(RpcError {
            code: -32602,
            message: "bad arguments".to_string(),
            data: None,
        }))
    );
    bounded(transport.close()).await;
}

#[tokio::test]
async fn notify_writes_one_notification_line_without_null_params() {
    let script = r#"read -r first
printf '%s\n' "$first" >&2
read -r second
printf '%s\n' "$second" >&2
i=0; while [ $i -lt 120 ]; do sleep 1; i=$((i+1)); done"#;
    let transport = spawn_script(script, SHORT_GRACE).await;
    bounded(transport.notify(outbound("notifications/initialized", Value::Null)))
        .await
        .expect("notify succeeds");
    bounded(transport.notify(outbound("notifications/progress", json!({"step": 2}))))
        .await
        .expect("notify succeeds");

    // The server echoes both lines before close takes its stdin. Close waits
    // for the stderr drain, so the tail is complete afterwards.
    let deadline = Instant::now() + LIMIT;
    while transport.stderr_tail().lines().count() < 2 && Instant::now() < deadline {
        tokio::time::sleep(POLL_INTERVAL).await;
    }
    bounded(transport.close()).await;
    assert_eq!(
        stderr_json_lines(&transport),
        vec![
            json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
            json!({"jsonrpc": "2.0", "method": "notifications/progress", "params": {"step": 2}}),
        ]
    );
    assert_eq!(
        bounded(transport.notify(outbound("notifications/initialized", Value::Null))).await,
        Err(CallError::Stopping)
    );
}

#[tokio::test]
async fn server_requests_get_a_ping_result_or_a_method_not_found_error() {
    // The server sends a ping and a sampling request, echoes both client
    // replies to stderr, then answers the client request with id 1.
    let script = r#"read -r request
printf '%s\n' '{"jsonrpc":"2.0","id":"p1","method":"ping"}'
read -r reply
printf '%s\n' "$reply" >&2
printf '%s\n' '{"jsonrpc":"2.0","id":7,"method":"sampling/createMessage","params":{}}'
read -r reply
printf '%s\n' "$reply" >&2
printf '%s\n' '{"jsonrpc":"2.0","method":"notifications/message","params":{}}'
printf '%s\n' 'not json'
printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"done":true}}'
i=0; while [ $i -lt 120 ]; do sleep 1; i=$((i+1)); done"#;
    let transport = spawn_script(script, SHORT_GRACE).await;
    let cancel = CancellationToken::new();
    let result = bounded(transport.request(outbound("tools/list", json!({})), &cancel)).await;
    assert_eq!(result, Ok(Ok(json!({"done": true}))));

    bounded(transport.close()).await;
    assert_eq!(
        stderr_json_lines(&transport),
        vec![
            json!({"jsonrpc": "2.0", "id": "p1", "result": {}}),
            json!({
                "jsonrpc": "2.0",
                "id": 7,
                "error": {
                    "code": -32601,
                    "message": "Unsupported client method; no user consent was obtained."
                }
            }),
        ]
    );
}

#[tokio::test]
async fn stderr_tail_keeps_the_last_4096_bytes() {
    // 904 'x' bytes followed by 4096 'y' bytes: 5000 bytes in total.
    let script = r#"head -c 904 /dev/zero | tr '\0' x >&2
head -c 4096 /dev/zero | tr '\0' y >&2
i=0; while [ $i -lt 120 ]; do sleep 1; i=$((i+1)); done"#;
    let transport = spawn_script(script, SHORT_GRACE).await;
    let deadline = Instant::now() + LIMIT;
    while !transport.stderr_tail().ends_with(&"y".repeat(100)) && Instant::now() < deadline {
        tokio::time::sleep(POLL_INTERVAL).await;
    }
    bounded(transport.close()).await;
    assert_eq!(transport.stderr_tail(), "y".repeat(4096));
}

#[tokio::test]
async fn stderr_tail_returns_short_output_unchanged() {
    let script = r#"printf 'line one\nline two\n' >&2
i=0; while [ $i -lt 120 ]; do sleep 1; i=$((i+1)); done"#;
    let transport = spawn_script(script, SHORT_GRACE).await;
    let deadline = Instant::now() + LIMIT;
    while !transport.stderr_tail().ends_with("two\n") && Instant::now() < deadline {
        tokio::time::sleep(POLL_INTERVAL).await;
    }
    bounded(transport.close()).await;
    assert_eq!(transport.stderr_tail(), "line one\nline two\n");
}

#[tokio::test]
async fn natural_exit_fails_the_pending_and_later_calls_with_status_and_stderr() {
    // The server reads the request, writes 476 'a' and 1024 'b' bytes to
    // stderr and exits with status 3 without answering.
    let script = r#"read -r line
head -c 476 /dev/zero | tr '\0' a >&2
head -c 1024 /dev/zero | tr '\0' b >&2
exit 3"#;
    let transport = spawn_script(script, SHORT_GRACE).await;
    let cancel = CancellationToken::new();
    let expected = format!(
        "server exited (exit status: 3); stderr: {}",
        "b".repeat(1024)
    );

    let result = bounded(transport.request(outbound("tools/call", json!({})), &cancel)).await;
    assert_eq!(result, Err(CallError::Transport(expected.clone())));
    let later = bounded(transport.request(outbound("tools/list", json!({})), &cancel)).await;
    assert_eq!(later, Err(CallError::Transport(expected.clone())));
    assert_eq!(
        bounded(transport.notify(outbound("notifications/initialized", Value::Null))).await,
        Err(CallError::Transport(expected))
    );
    bounded(transport.close()).await;
}

#[tokio::test]
async fn natural_exit_with_short_stderr_reports_the_whole_trimmed_tail() {
    let script = r#"read -r line
printf '  boom\n' >&2
exit 4"#;
    let transport = spawn_script(script, SHORT_GRACE).await;
    let cancel = CancellationToken::new();
    let result = bounded(transport.request(outbound("tools/call", json!({})), &cancel)).await;
    assert_eq!(
        result,
        Err(CallError::Transport(
            "server exited (exit status: 4); stderr: boom".to_string()
        ))
    );
    bounded(transport.close()).await;
}

#[tokio::test]
async fn natural_exit_without_stderr_reports_only_the_status() {
    let transport = spawn_script("read -r line; exit 5", SHORT_GRACE).await;
    let cancel = CancellationToken::new();
    let result = bounded(transport.request(outbound("tools/call", json!({})), &cancel)).await;
    assert_eq!(
        result,
        Err(CallError::Transport(
            "server exited (exit status: 5)".to_string()
        ))
    );
    bounded(transport.close()).await;
}

#[tokio::test]
async fn child_exit_after_shutdown_begins_interrupts_a_pending_call() {
    let transport = spawn_script("read -r line; exit 0", SHORT_GRACE).await;
    let (reply, result) = oneshot::channel();
    transport.pending.lock().await.insert(1, reply);

    // Drive the shutdown race deterministically: close has published stopping,
    // but the child exits before the close worker can notify its owner.
    transport.stopping.store(true, Ordering::Release);
    bounded(write_line(&transport.stdin, "exit"))
        .await
        .expect("release the child");
    let outcome = bounded(result).await.expect("owner completes pending call");
    bounded(transport.close()).await;
    assert_eq!(outcome, Err(CallError::Interrupted));
}

#[tokio::test]
async fn close_interrupts_a_pending_request() {
    let script = "read -r line; i=0; while [ $i -lt 120 ]; do sleep 1; i=$((i+1)); done";
    let transport = Arc::new(spawn_script(script, SHORT_GRACE).await);
    let request = {
        let transport = transport.clone();
        tokio::spawn(async move {
            let cancel = CancellationToken::new();
            transport
                .request(outbound("tools/call", json!({})), &cancel)
                .await
        })
    };
    let deadline = Instant::now() + LIMIT;
    while transport.pending.lock().await.is_empty() && Instant::now() < deadline {
        tokio::task::yield_now().await;
    }
    assert_eq!(
        transport.pending.lock().await.len(),
        1,
        "request is pending"
    );

    bounded(transport.close()).await;
    let result = bounded(request).await.expect("request task completes");
    assert_eq!(result, Err(CallError::Interrupted));
}

#[tokio::test]
async fn close_returns_only_after_a_stubborn_leader_is_killed_and_reaped() {
    // The leader and its `sleep` ignore SIGTERM, so cleanup waits the grace
    // window and then sends SIGKILL. The leader answers request 1 after it
    // has installed the ignore disposition, so close cannot signal it earlier.
    let script = r#"trap '' TERM
read -r line
printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{}}'
i=0; while [ $i -lt 120 ]; do sleep 1; i=$((i+1)); done"#;
    let transport = spawn_script(script, SHORT_GRACE).await;
    let pid = transport.pid();
    let cancel = CancellationToken::new();
    let result = bounded(transport.request(outbound("tools/list", json!({})), &cancel)).await;
    assert_eq!(result, Ok(Ok(json!({}))));

    let started = Instant::now();
    bounded(transport.close()).await;
    assert_eq!(
        transport.dead.lock().await.as_deref(),
        Some("server exited (signal: 9 (SIGKILL))")
    );
    assert!(
        process_group_gone(pid),
        "process group {pid} still exists when close returns"
    );
    assert!(
        started.elapsed() >= SHORT_GRACE,
        "close returned after {:?}, before the {SHORT_GRACE:?} grace window",
        started.elapsed()
    );

    // A second close returns the same completion; later calls are rejected.
    bounded(transport.close()).await;
    let cancel = CancellationToken::new();
    assert_eq!(
        bounded(transport.request(outbound("tools/list", json!({})), &cancel)).await,
        Err(CallError::Stopping)
    );
    assert_eq!(
        bounded(transport.notify(outbound("notifications/initialized", Value::Null))).await,
        Err(CallError::Stopping)
    );
}

#[tokio::test]
async fn close_kills_descendants_that_ignore_sigterm() {
    // Three background descendants in the server's process group ignore
    // SIGTERM. The last one answers request 1 once all of them are started.
    let script = r#"read -r line
(trap '' TERM; exec sleep 30) &
(trap '' TERM; exec sleep 30) &
(trap '' TERM; printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{}}'; exec sleep 30) &
i=0; while [ $i -lt 120 ]; do sleep 1; i=$((i+1)); done"#;
    let transport = spawn_script(script, SHORT_GRACE).await;
    let pid = transport.pid();
    let cancel = CancellationToken::new();
    let result = bounded(transport.request(outbound("tools/list", json!({})), &cancel)).await;
    assert_eq!(result, Ok(Ok(json!({}))));

    bounded(transport.close()).await;
    assert!(
        process_group_gone(pid),
        "process group {pid} still exists when close returns"
    );
}

#[tokio::test]
async fn close_lets_a_descendant_finish_its_sigterm_handler_within_the_grace() {
    // The leader exits on SIGTERM at once. The descendant handles SIGTERM by
    // sleeping 200 ms and writing to stderr; the 5 s grace window covers it,
    // so it is not killed with SIGKILL before it writes.
    let script = r#"read -r line
(trap 'sleep 0.2; printf "descendant done\n" >&2; exit 0' TERM
 printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{}}'
 i=0; while [ $i -lt 120 ]; do sleep 1; i=$((i+1)); done) &
i=0; while [ $i -lt 120 ]; do sleep 1; i=$((i+1)); done"#;
    let transport = spawn_script(script, Duration::from_secs(5)).await;
    let pid = transport.pid();
    let cancel = CancellationToken::new();
    let result = bounded(transport.request(outbound("tools/list", json!({})), &cancel)).await;
    assert_eq!(result, Ok(Ok(json!({}))));

    bounded(transport.close()).await;
    assert_eq!(transport.stderr_tail(), "descendant done\n");
    assert!(process_group_gone(pid), "process group {pid} still exists");
}

#[tokio::test]
async fn close_observes_the_group_for_a_second_grace_window_after_sigkill() {
    use std::os::unix::process::{CommandExt, ExitStatusExt};

    // The leader ignores SIGTERM, so the first grace window runs to its end
    // before SIGKILL. A second member of the server's process group is a
    // child of this test process: once a signal ends it, it stays a zombie
    // in the group until this test reaps it, so the group stays present for
    // the whole second grace window that follows SIGKILL.
    let script = r#"trap '' TERM
read -r line
printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{}}'
i=0; while [ $i -lt 120 ]; do sleep 1; i=$((i+1)); done"#;
    let transport = spawn_script(script, SHORT_GRACE).await;
    let pid = transport.pid();
    let cancel = CancellationToken::new();
    let result = bounded(transport.request(outbound("tools/list", json!({})), &cancel)).await;
    assert_eq!(result, Ok(Ok(json!({}))));

    let mut member = std::process::Command::new("/bin/sleep")
        .arg("30")
        .process_group(pid as i32)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn a member of the server process group");

    let started = Instant::now();
    bounded(transport.close()).await;
    let elapsed = started.elapsed();
    let status = member.wait().expect("reap the group member");

    assert_eq!(status.signal(), Some(Signal::SIGTERM as i32));
    assert!(
        elapsed >= SHORT_GRACE * 2,
        "close returned after {elapsed:?}, before two {SHORT_GRACE:?} grace windows"
    );
    assert!(process_group_gone(pid), "process group {pid} still exists");
}
