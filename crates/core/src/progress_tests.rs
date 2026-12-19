use super::*;

#[test]
fn stall_kinds_have_the_documented_record_names() {
    // docs/manual/limits.md: the record's `kind` is `repeated_call`,
    // `repeated_failure` or `repeated_cycle`.
    assert_eq!(StallKind::RepeatedCall.as_str(), "repeated_call");
    assert_eq!(StallKind::RepeatedFailure.as_str(), "repeated_failure");
    assert_eq!(StallKind::RepeatedCycle.as_str(), "repeated_cycle");
}

#[test]
fn stall_text_names_the_tool_and_the_count() {
    // docs/manual/limits.md, without the `no progress: ` prefix that
    // `AgentError::NoProgress` adds.
    let stall = |kind| Stall {
        kind,
        tool: "read".into(),
        count: 5,
    };
    assert_eq!(
        stall(StallKind::RepeatedCall).to_string(),
        "the same read call repeated 5 times in a row"
    );
    assert_eq!(
        stall(StallKind::RepeatedFailure).to_string(),
        "5 tool calls in a row failed (last: read)"
    );
    assert_eq!(
        stall(StallKind::RepeatedCycle).to_string(),
        "a tool-call cycle repeated 5 times without progress (last: read)"
    );
}
