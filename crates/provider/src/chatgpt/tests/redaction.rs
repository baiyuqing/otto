//! Tests for credential redaction of stream events and of the final response.

use super::*;

const ACCESS_TOKEN: &str = "fixture-token-value";
const ACCOUNT_ID: &str = "acct-fixture";

fn tool_delta(id: &str, name: &str, arguments: &str) -> StreamEvent {
    StreamEvent::ToolCallDelta {
        tool_call_id: id.into(),
        tool_name: name.into(),
        arguments: arguments.into(),
    }
}

fn reasoning(text: &str) -> StreamEvent {
    StreamEvent::ReasoningDelta { text: text.into() }
}

fn text(text: &str) -> StreamEvent {
    StreamEvent::TextDelta { text: text.into() }
}

/// Each step feeds one event and lists exactly what the sink receives. A
/// suffix that could still become a secret is held until the next delta of
/// the same stream or until `flush`.
#[test]
fn stream_events_are_redacted_and_held_tails_are_released_in_order() {
    let secrets = [ACCESS_TOKEN.to_owned(), ACCOUNT_ID.to_owned()];
    let marker = redaction_marker(&secrets);
    let redactor = Redactor::new(&secrets);
    let mut events = EventRedactor::new(&redactor);
    let retry = StreamEvent::Retry {
        attempt: 2,
        max_attempts: 7,
        delay: Duration::from_millis(1),
        reason: "connection interrupted".into(),
        interrupted_output: true,
    };
    let steps = vec![
        // "fixture-" is a prefix of the access token, so it is held.
        (reasoning("think fixture-"), vec![reasoning("think ")]),
        // Text releases the held reasoning tail first.
        (text("answer"), vec![reasoning("fixture-"), text("answer")]),
        // No reasoning tail is held, so only the text is forwarded.
        (text(" acct-"), vec![text(" ")]),
        // A tool call start carries identifiers and no arguments.
        (
            tool_delta("call_1", "get_time", ""),
            vec![tool_delta("call_1", "get_time", "")],
        ),
        (
            tool_delta("call_1", "get_time", "{\"k\":\"fixture-token"),
            vec![tool_delta("call_1", "get_time", "{\"k\":\"")],
        ),
        (
            tool_delta("call_1", "get_time", "-value\"}"),
            vec![tool_delta("call_1", "get_time", &format!("{marker}\"}}"))],
        ),
        (
            tool_delta("call_2", "get_time", "{\"a\":\"acct-"),
            vec![tool_delta("call_2", "get_time", "{\"a\":\"")],
        ),
        // Every field is empty after holding the tail, so nothing is sent.
        (tool_delta("", "", "fixture-"), vec![]),
        (retry.clone(), vec![retry]),
    ];
    for (index, (input, want)) in steps.into_iter().enumerate() {
        let mut got = Vec::new();
        events.emit(input, &mut |event| got.push(event));
        assert_eq!(got, want, "step {index}");
    }

    let mut flushed = Vec::new();
    events.flush(&mut |event| flushed.push(event));
    assert_eq!(
        flushed,
        vec![
            text("acct-"),
            tool_delta("call_2", "get_time", "acct-"),
            tool_delta("", "", "fixture-"),
        ]
    );
}

#[test]
fn flush_releases_a_held_reasoning_tail() {
    let secrets = [ACCESS_TOKEN.to_owned(), ACCOUNT_ID.to_owned()];
    let redactor = Redactor::new(&secrets);
    let mut events = EventRedactor::new(&redactor);
    events.emit(reasoning("see acct-"), &mut |event| {
        assert_eq!(event, reasoning("see "));
    });
    let mut flushed = Vec::new();
    events.flush(&mut |event| flushed.push(event));
    assert_eq!(flushed, vec![reasoning("acct-")]);
}

/// The stream ends with a blank line after `response.completed`, so the
/// response is returned as soon as the terminal event is decoded, before the
/// body closes.
#[tokio::test]
async fn the_response_completed_before_end_of_body_is_redacted() {
    let marker = redaction_marker(&[ACCESS_TOKEN.to_owned(), ACCOUNT_ID.to_owned()]);
    let stream = format!(
        concat!(
            "event: response.output_text.delta\n",
            "data: {{\"type\":\"response.output_text.delta\",\"delta\":\"before {token} after {account}\"}}\n",
            "\n",
            "event: response.output_item.added\n",
            "data: {{\"type\":\"response.output_item.added\",\"item\":{{\"type\":\"function_call\",\"id\":\"item_1\",\"call_id\":\"call-{account}\",\"name\":\"get_time\"}}}}\n",
            "\n",
            "event: response.function_call_arguments.delta\n",
            "data: {{\"type\":\"response.function_call_arguments.delta\",\"item_id\":\"item_1\",\"delta\":\"{{\\\"k\\\":\\\"{token}\\\"}}\"}}\n",
            "\n",
            "event: response.completed\n",
            "data: {{\"type\":\"response.completed\",\"response\":{{\"status\":\"completed\"}}}}\n",
            "\n",
        ),
        token = ACCESS_TOKEN,
        account = ACCOUNT_ID,
    );
    let server = testserver::spawn(move |_| sse_response(&stream)).await;
    let client = trusted_test_client(&server.url, static_tokens(ACCESS_TOKEN), ACCOUNT_ID);
    let (settlement, events) = complete(&client, &Request::default()).await;
    let message = settlement.result.unwrap().message;
    assert_eq!(message.blocks.len(), 2);
    assert_eq!(message.blocks[0].block_type, BlockType::Text);
    assert_eq!(
        message.blocks[0].text,
        format!("before {marker} after {marker}")
    );
    assert_eq!(message.blocks[1].block_type, BlockType::ToolCall);
    assert_eq!(message.blocks[1].tool_call_id, format!("call-{marker}"));
    assert_eq!(message.blocks[1].tool_name, "get_time");
    assert_eq!(
        message.blocks[1].arguments.as_ref().unwrap().get(),
        format!("{{\"k\":\"{marker}\"}}")
    );
    let streamed: String = events
        .iter()
        .filter_map(|event| match event {
            StreamEvent::TextDelta { text } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(streamed, format!("before {marker} after {marker}"));
}

/// A tool-call delta is dropped only when its id, name and forwarded
/// arguments are all empty. An empty id alone does not drop it.
#[test]
fn a_tool_call_delta_with_an_empty_id_is_forwarded() {
    let secrets = [ACCESS_TOKEN.to_owned(), ACCOUNT_ID.to_owned()];
    let redactor = Redactor::new(&secrets);
    let mut events = EventRedactor::new(&redactor);
    let mut got = Vec::new();
    for input in [
        tool_delta("", "get_time", ""),
        tool_delta("", "", "{}"),
        tool_delta("", "get_time", "{\"k\":1}"),
    ] {
        events.emit(input, &mut |event| got.push(event));
    }
    assert_eq!(
        got,
        vec![
            tool_delta("", "get_time", ""),
            tool_delta("", "", "{}"),
            tool_delta("", "get_time", "{\"k\":1}"),
        ]
    );
}
