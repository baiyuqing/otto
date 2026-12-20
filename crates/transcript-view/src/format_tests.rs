//! Argument formatting of JSON that carries insignificant whitespace, and the
//! phase preview at its character limit.

use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use super::*;

/// `(format_args, format_args_compact)` of `input`, computed on a worker
/// thread. A formatter that stops advancing through its input fails the test
/// after 10 seconds instead of hanging the test run.
fn formatted(input: &str) -> (String, String) {
    let raw = RawValue::from_string(input.to_string()).expect("valid json");
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let _ = sender.send((format_args(Some(&raw)), format_args_compact(Some(&raw))));
    });
    receiver
        .recv_timeout(Duration::from_secs(10))
        .unwrap_or_else(|error| panic!("formatting {input:?} did not finish: {error}"))
}

#[test]
fn whitespace_between_tokens_is_dropped() {
    // Each whitespace byte directly follows a closing quote. A formatter that
    // mishandles whitespace then returns a wrong string and stops, instead of
    // repeating one token without end.
    let (pretty, compact) = formatted("[\"a\" ,\"b\"\n,\"c\"\t,\"d\"\r]");
    assert_eq!(compact, r#"["a","b","c","d"]"#);
    assert_eq!(pretty, "[\n  \"a\",\n  \"b\",\n  \"c\",\n  \"d\"\n]");
}

#[test]
fn empty_containers_with_inner_whitespace_print_as_empty() {
    // JSON.stringify(value, null, 2) prints an empty object or array as `{}`
    // or `[]`, whatever whitespace the source held between the brackets.
    let cases = [
        ("{ }", "{}", "{}"),
        ("[\n\t]", "[]", "[]"),
        (
            "{\"a\":{ },\"b\":[\r\n ]}",
            "{\n  \"a\": {},\n  \"b\": []\n}",
            r#"{"a":{},"b":[]}"#,
        ),
    ];
    for (input, want_pretty, want_compact) in cases {
        let (pretty, compact) = formatted(input);
        assert_eq!(pretty, want_pretty, "pretty {input:?}");
        assert_eq!(compact, want_compact, "compact {input:?}");
    }
}

fn started_phase(args: &str) -> Option<String> {
    let event = format!(r#"{{"type":"tool_call_started","tool_name":"read","tool_args":{args}}}"#);
    phase(&serde_json::from_str(&event).expect("event decodes"))
}

#[test]
fn phase_preview_shows_arguments_of_exactly_the_limit_in_full() {
    // A JSON string of 58 characters plus its two quotes is 60 characters,
    // exactly PHASE_ARGS_LIMIT.
    let exact = format!("\"{}\"", "x".repeat(58));
    assert_eq!(exact.chars().count(), PHASE_ARGS_LIMIT);
    assert_eq!(
        started_phase(&exact).as_deref(),
        Some(&*format!("running read {exact}"))
    );

    // One character more: the preview keeps 59 characters and an ellipsis.
    let over = format!("\"{}\"", "x".repeat(59));
    assert_eq!(
        started_phase(&over).as_deref(),
        Some(&*format!("running read \"{}…", "x".repeat(58)))
    );
}
