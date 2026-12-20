//! Unit tests of the scripted provider's replies, its script order, the
//! approval id substitution, the manual compaction settings and `NoTools`.

use serde_json::{Value, json};

use super::*;

/// The JSON payloads of the `data:` events of an SSE reply; `[DONE]` stays text.
fn events(reply: &str) -> Vec<Value> {
    reply
        .split("\n\n")
        .filter(|frame| !frame.is_empty())
        .map(|frame| {
            let data = frame.strip_prefix("data: ").expect("an SSE data event");
            serde_json::from_str(data).unwrap_or_else(|_| Value::String(data.to_string()))
        })
        .collect()
}

#[test]
fn two_tool_calls_stream_as_one_delta_then_a_tool_calls_finish() {
    let reply = two_tool_call_reply(
        "call_1",
        "bash",
        r#"{"command":"ls"}"#,
        "call_2",
        "read",
        r#"{"path":"a.txt"}"#,
    );

    assert_eq!(
        events(&reply),
        [
            json!({"choices":[{"delta":{"tool_calls":[
                {"index":0,"id":"call_1","type":"function",
                 "function":{"name":"bash","arguments":"{\"command\":\"ls\"}"}},
                {"index":1,"id":"call_2","type":"function",
                 "function":{"name":"read","arguments":"{\"path\":\"a.txt\"}"}}
            ]}}]}),
            json!({"choices":[{"delta":{},"finish_reason":"tool_calls"}]}),
            json!("[DONE]"),
        ]
    );
}

fn script(replies: Vec<String>) -> Script {
    Script {
        replies,
        served: Arc::new(AtomicUsize::new(0)),
    }
}

#[test]
fn replies_are_served_in_script_order_and_then_run_out() {
    let script = script(vec![text_reply("first"), text_reply("second")]);
    let body = r#"{"messages":[]}"#;

    assert_eq!(next_reply(&script, body), text_reply("first"));
    assert_eq!(next_reply(&script, body), text_reply("second"));
    assert_eq!(next_reply(&script, body), text_reply("out of script"));
    assert_eq!(script.served.load(Ordering::SeqCst), 3);
}

#[test]
fn the_approval_id_placeholder_takes_the_id_bound_in_the_system_prompt() {
    let script = script(vec![tool_call_reply(
        "call_1",
        "approval_withdraw",
        r#"{"id":"$EXACT_APPROVAL_ID"}"#,
    )]);
    let body = json!({"messages":[
        {"role":"user","content":"withdraw my request"},
        {"role":"system","content":"Rules. Only withdraw request apr-42. Nothing else."}
    ]})
    .to_string();

    assert_eq!(
        next_reply(&script, &body),
        tool_call_reply("call_1", "approval_withdraw", r#"{"id":"apr-42"}"#)
    );
}

#[test]
fn manual_compaction_is_never_automatic_and_has_usable_windows() {
    let settings = manual_compaction();
    assert!(!settings.auto);
    assert!(settings.reserve_tokens > 0, "{settings:?}");
    assert!(
        settings.working_window > settings.reserve_tokens,
        "{settings:?}"
    );
    assert!(
        settings.hard_input_window > settings.working_window,
        "{settings:?}"
    );
    assert!(settings.keep_recent_tokens >= 0, "{settings:?}");
}

#[test]
fn no_tools_defines_no_tool() {
    assert_eq!(NoTools.definitions(), Vec::new());
}
