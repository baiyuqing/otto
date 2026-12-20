//! The error body size cap of the OpenAI-compatible overflow classifier.
use super::*;

#[test]
fn a_body_of_exactly_the_cap_is_classified() {
    let base = r#"{"code":"context_length_exceeded"}"#;
    let at_cap = format!("{base}{}", " ".repeat(MAX_ERROR_BODY - base.len()));
    assert_eq!(at_cap.len(), MAX_ERROR_BODY);
    assert_eq!(
        classify_overflow(400, at_cap.as_bytes()),
        Some(ContextOverflowError {
            status: 400,
            code: "context_length_exceeded".into(),
            current_tokens: 0,
            maximum_tokens: 0,
        })
    );
    let over_cap = format!("{at_cap} ");
    assert_eq!(classify_overflow(400, over_cap.as_bytes()), None);
}
