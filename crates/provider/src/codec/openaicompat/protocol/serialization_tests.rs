//! Wire serialization of response-side tool call fragments.
use super::*;

#[test]
fn a_tool_call_index_is_written_only_when_non_zero() {
    let fragment = |index| WireToolCall {
        index,
        ..WireToolCall::default()
    };
    assert_eq!(
        serde_json::to_string(&fragment(0)).unwrap(),
        r#"{"function":{}}"#
    );
    assert_eq!(
        serde_json::to_string(&fragment(2)).unwrap(),
        r#"{"index":2,"function":{}}"#
    );
    assert_eq!(
        serde_json::to_string(&fragment(-1)).unwrap(),
        r#"{"index":-1,"function":{}}"#
    );
}
