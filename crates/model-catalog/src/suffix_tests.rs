//! A date suffix is stripped only when every field has the documented shape,
//! and `ModelLimits::for_model` answers like `resolve_model_limits`.

use super::*;

#[test]
fn for_model_resolves_through_the_catalog() {
    let limits = ModelLimits::for_model("gpt-4o-2024-05-13");
    assert_eq!(limits, resolve_model_limits("gpt-4o-2024-05-13"));
    assert!(limits.known);
    assert_eq!(limits.max_output_tokens, 4_096);
    assert_eq!(limits.source_url, OPENAI_MODEL_SOURCE_URL);

    assert_eq!(
        ModelLimits::for_model("gpt-unknown"),
        ModelLimits::default()
    );
}

#[test]
fn an_openai_date_suffix_with_any_malformed_field_is_not_stripped() {
    assert!(resolve_model_limits("gpt-4o-2024-05-13").known);
    assert!(resolve_model_limits("gpt-4o-2025-01-02").known);
    for model in [
        // Each case breaks one field of `-YYYY-MM-DD`.
        "gpt-4o_2025-01-02",
        "gpt-4o-20x5-01-02",
        "gpt-4o-2025_01-02",
        "gpt-4o-2025-0x-02",
        "gpt-4o-2025-01_02",
        "gpt-4o-2025-01-0x",
    ] {
        let got = resolve_model_limits(model);
        assert!(!got.known, "{model}");
        assert_eq!(got, ModelLimits::default(), "{model}");
    }
}

#[test]
fn an_anthropic_date_suffix_needs_a_hyphen_and_eight_digits() {
    assert!(resolve_model_limits("claude-sonnet-4-5-20250929").known);
    for model in ["claude-sonnet-4-5-2025092x", "claude-sonnet-4-5x20250929"] {
        let got = resolve_model_limits(model);
        assert!(!got.known, "{model}");
        assert_eq!(got, ModelLimits::default(), "{model}");
    }
}
