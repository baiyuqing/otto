//! Exact-output tests for [`super`] (`urlprivacy.rs`): input-size limits,
//! the ambiguity rules of `userinfo_forms`, the authority fallback of
//! `has_userinfo_password`, and the lexical helpers that select candidate
//! userinfo. Each case asserts the complete list of forms in order.

use super::{
    MAX_USERINFO_INPUT_BYTES, has_userinfo_password, lexical_userinfo_candidates, url_secret_forms,
    userinfo_forms, valid_percent_escapes,
};
use crate::safetext;

fn strings(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| value.to_string()).collect()
}

#[track_caller]
fn exact(raw: &str, want: &[&str], want_ambiguous: bool) {
    let (values, ambiguous) = userinfo_forms(raw.as_bytes());
    assert_eq!(
        (values, ambiguous),
        (strings(want), want_ambiguous),
        "{raw:?}"
    );
}

/// `prefix` padded with path bytes to exactly `len` bytes.
fn padded(prefix: &str, len: usize) -> String {
    format!("{prefix}{}", "a".repeat(len - prefix.len()))
}

#[test]
fn userinfo_forms_scans_a_value_of_exactly_the_input_limit() {
    let at_limit = padded("http://user:pass@host/", MAX_USERINFO_INPUT_BYTES);
    exact(&at_limit, &["user:pass", "user", "pass"], false);
    let over_limit = padded("http://user:pass@host/", MAX_USERINFO_INPUT_BYTES + 1);
    exact(&over_limit, &[], true);
}

#[test]
fn has_userinfo_password_checks_a_value_of_exactly_the_input_limit() {
    let at_limit = padded("postgres://user:pass@db.test/", MAX_USERINFO_INPUT_BYTES);
    assert!(has_userinfo_password(at_limit.as_bytes()));
    let over_limit = padded(
        "postgres://user:pass@db.test/",
        MAX_USERINFO_INPUT_BYTES + 1,
    );
    assert!(!has_userinfo_password(over_limit.as_bytes()));
}

#[test]
fn has_userinfo_password_reads_the_authority_of_an_opaque_url() {
    // `jdbc:` makes the Go parser return an opaque URL with an empty host, so
    // the answer comes from the authority text after `://`.
    for (value, want) in [
        ("jdbc:postgresql://user:pass@db.test/app", true),
        ("jdbc:postgresql://user@db.test:5432/app", false),
        ("jdbc:postgresql://user:@db.test/app", false),
        ("jdbc:postgresql://user:p@ss@db.test/app", true),
    ] {
        assert_eq!(has_userinfo_password(value.as_bytes()), want, "{value}");
    }
}

#[test]
fn an_empty_username_and_repeated_forms_are_recorded_once() {
    exact("http://:pass@host", &[":pass", "pass"], false);
}

#[test]
fn the_parsed_userinfo_adds_its_re_encoded_form() {
    // Go's `Userinfo.String` escapes `!` in a password as `%21`.
    exact(
        "http://user:p!ss@host",
        &["user:p!ss", "user", "p!ss", "user:p%21ss"],
        false,
    );
}

#[test]
fn a_long_password_within_the_input_limit_is_complete() {
    let password = "p".repeat(8000);
    let raw = format!("http://user:{password}@host");
    let userinfo = format!("user:{password}");
    exact(&raw, &[&userinfo, "user", &password], false);
}

#[test]
fn each_ambiguity_reason_alone_makes_a_single_at_authority_ambiguous() {
    let forms = &["user:pass", "user", "pass"];
    // The authority parses but has no host.
    exact("http://user:pass@", forms, true);
    // The authority parses but the whole value does not (control byte).
    exact("http://user:pass@host/pa\tth", forms, true);
    // Both parse, but the query holds an invalid percent escape.
    exact("http://user:pass@host/?q=%zz", forms, true);
}

#[test]
fn a_multi_at_authority_without_backslash_is_not_read_lexically() {
    // The path segment `x:y@z` is outside the authority and is not recorded.
    exact(
        "http://a:b@c@host/x:y@z",
        &["a:b", "a", "b", "c", "a:b@c"],
        true,
    );
}

#[test]
fn a_multi_at_authority_stops_at_the_value_count_bound() {
    let segments: Vec<String> = (0..600).map(|index| format!("a{index}")).collect();
    let raw = format!("http://{}@h", segments.join("@"));
    let (values, ambiguous) = userinfo_forms(raw.as_bytes());
    assert!(ambiguous);
    assert_eq!(values, segments[..safetext::MAX_SECRET_VALUES].to_vec());
}

#[test]
fn an_invalid_scheme_is_read_lexically_without_parsed_forms() {
    // `1x` is not a scheme (it must start with a letter), so the value is
    // not a normal URL and only the lexical forms are recorded.
    exact("1x://user:p!ss@host", &["user:p!ss", "user", "p!ss"], true);
}

#[test]
fn a_scheme_prefix_inside_a_candidate_adds_the_remainder_as_a_candidate() {
    exact(
        "http:user:pass@host",
        &["http:user:pass", "http", "user:pass", "user", "pass"],
        true,
    );
}

#[test]
fn lexical_candidates_skip_the_scheme_and_its_slashes() {
    for (raw, want) in [
        (
            r"https:\\user:pass@example.test\path",
            r"user:pass@example.test\path",
        ),
        ("https:/user:pass@example.test", "user:pass@example.test"),
        ("user:pass@example.test", "user:pass@example.test"),
        ("a@b:", "a@b:"),
        ("http://", ""),
        ("x:/", ""),
        ("//user@host?q", "user@host"),
    ] {
        assert_eq!(
            lexical_userinfo_candidates(raw.as_bytes()),
            want.as_bytes(),
            "{raw:?}"
        );
    }
}

#[test]
fn percent_escapes_need_two_hex_digits_each() {
    for (raw, want) in [
        ("a%41", true),
        ("abc%41%zz", false),
        ("%z1x", false),
        ("%1zx", false),
        ("%4", false),
        ("ab%4", false),
        ("%", false),
        ("plain", true),
    ] {
        assert_eq!(valid_percent_escapes(raw.as_bytes()), want, "{raw:?}");
    }
}

#[test]
fn query_values_start_after_the_question_mark() {
    assert_eq!(
        url_secret_forms("http://h/p=?flag").raw,
        Vec::<String>::new()
    );
    assert_eq!(
        url_secret_forms("http://h/?key=a+b").raw,
        strings(&["a+b", "a b"])
    );
}
