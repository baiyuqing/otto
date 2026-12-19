use std::ops::Range;

use super::connection_strings::finding_ranges;

/// The byte range of the only occurrence of `value` in `text`.
fn range_of(text: &str, value: &str) -> Range<usize> {
    assert_eq!(text.matches(value).count(), 1, "{value} occurs once");
    let start = text.find(value).expect("value present");
    start..start + value.len()
}

#[test]
fn url_password_userinfo_range_excludes_placeholders_and_empty_passwords() {
    let text = "db postgres://reader:pw-value-1@db.internal/app";
    assert_eq!(finding_ranges(text), vec![range_of(text, "pw-value-1")]);
    for text in [
        "db postgres://reader:changeme@db.internal/app",
        "db postgres://reader:@db.internal/app",
    ] {
        assert_eq!(finding_ranges(text), Vec::<Range<usize>>::new(), "{text}");
    }
}

#[test]
fn url_query_ranges_cover_sensitive_values_before_the_fragment() {
    let text = concat!(
        "see https://service.invalid/path?mode=read&token=opaque-value-123",
        ";sig=abc123def&empty=&password=changeme#token=fragment-value tail"
    );
    assert_eq!(
        finding_ranges(text),
        vec![
            range_of(text, "opaque-value-123"),
            range_of(text, "abc123def"),
        ]
    );
}

#[test]
fn url_query_signature_key_is_matched_without_case() {
    let text = "get https://service.invalid/object?X=1&Signature=sig-value-77";
    assert_eq!(finding_ranges(text), vec![range_of(text, "sig-value-77")]);
}

#[test]
fn url_query_first_pair_key_starts_after_the_question_mark() {
    // The first key is "sig" exactly; a key that included the '?' or the path
    // byte before it would not match the signature names.
    let text = "get https://service.invalid/object?sig=sig-value-88&X=1";
    assert_eq!(finding_ranges(text), vec![range_of(text, "sig-value-88")]);
}
