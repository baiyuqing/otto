//! Exact results of the heuristic predicates, the assignment-line scanner and
//! the structural egress checks in `heuristics.rs`.

use super::*;

/// A strong-prefixed token of `prefix` followed by `length` ASCII letters.
fn prefixed(prefix: &str, length: usize) -> String {
    format!("{prefix}{}", "a".repeat(length))
}

fn range_of(text: &str, needle: &str) -> std::ops::Range<usize> {
    let start = text.find(needle).expect("needle in text");
    start..start + needle.len()
}

#[test]
fn placeholder_accepts_dummy_and_test_only_prefixes() {
    assert!(placeholder("dummy-credential-value"));
    assert!(placeholder("test_only_value_1"));
    assert!(placeholder("example-value-123"));
    assert!(!placeholder("opaque-value-123"));
    let redactor = Redactor::new(&[]);
    for text in [
        "password=dummy-credential-value",
        "password=test-only-value-1",
    ] {
        assert_eq!(redactor.redact_record_text(text), text);
    }
}

#[test]
fn sensitive_key_accepts_each_documented_suffix() {
    for key in [
        "db_password",
        "aws_access_key_id",
        "aws_access_key",
        "app_secret_key",
        "db_credentials",
        "db_credential",
        "wallet_mnemonic",
        "wallet_seed_phrase",
        "wallet_recovery_phrase",
        "github_access_token",
        "aws_secret_access_key",
    ] {
        assert!(sensitive_key(key), "{key}");
    }
    for key in ["author", "keyboard", "password_hint", "seed_count"] {
        assert!(!sensitive_key(key), "{key}");
    }
}

#[test]
fn credential_value_measures_length_after_trimming_quotes() {
    assert!(!credential_value("\"abc1234\""));
    assert!(!credential_value("  abc1234 ;"));
    assert!(credential_value("'abcd1234',"));
}

#[test]
fn strong_prefixed_token_trims_punctuation_and_requires_twenty_bytes() {
    let token = prefixed("sk-", 24);
    assert!(strong_prefixed_token(&format!("\"{token}\",")));
    assert!(strong_prefixed_token(&format!("({token})")));
    let text = format!("value \"{token}\", next");
    assert_eq!(
        independent_finding_ranges(&text),
        vec![range_of(&text, &token)]
    );
    assert!(strong_prefixed_token(&prefixed("sk-", 17)));
    assert!(!strong_prefixed_token(&prefixed("sk-", 16)));
}

#[test]
fn strong_prefixed_token_accepts_each_documented_prefix() {
    for prefix in [
        "sk-",
        "ghp_",
        "gho_",
        "github_pat_",
        "xoxb-",
        "xoxp-",
        "xoxa-",
        "AKIA",
    ] {
        assert!(strong_prefixed_token(&prefixed(prefix, 20)), "{prefix}");
    }
    assert!(!strong_prefixed_token(&prefixed("xoxc-", 20)));
    assert!(!strong_prefixed_token(&prefixed("ghs_", 20)));
}

#[test]
fn bearer_authorization_value_range_is_exact() {
    let text = "Authorization: Bearer opaque-value-123";
    assert_eq!(heuristic_finding_ranges(text), vec![22..38]);
    assert!(heuristic_secret(text));
    let tabbed = "authorization:\tbearer \topaque-value-123";
    assert_eq!(
        heuristic_finding_ranges(tabbed),
        vec![range_of(tabbed, "opaque-value-123")]
    );
    let quoted_key = "\"Authorization\": Bearer opaque-value-123";
    assert_eq!(
        heuristic_finding_ranges(quoted_key),
        vec![range_of(quoted_key, "opaque-value-123")]
    );
    let redactor = Redactor::new(&[]);
    assert_eq!(
        redactor.redact_record_text(text),
        format!("Authorization: Bearer {REDACTION_MARKER}")
    );
    for benign in [
        "Authorization: Bearer",
        "Authorization: Bearer\u{3000}",
        "Authorization: Bearerx opaque-value-123",
        "Authorization: Digest opaque-value-123",
        "Authorization: Bearer short",
    ] {
        assert!(heuristic_finding_ranges(benign).is_empty(), "{benign:?}");
        assert!(!heuristic_secret(benign), "{benign:?}");
    }
}

#[test]
fn assignment_lines_report_every_line_at_its_own_offset() {
    let first = "opaque-value-123";
    let second = "second-value-456";
    let text = format!(
        "first line\r\nAuthorization: Bearer {first}\nnote\nAuthorization: Bearer {second}\n"
    );
    assert_eq!(
        heuristic_finding_ranges(&text),
        vec![range_of(&text, first), range_of(&text, second)]
    );
    assert_eq!(
        Redactor::new(&[]).redact_record_text(&text),
        format!(
            "first line\r\nAuthorization: Bearer {REDACTION_MARKER}\nnote\nAuthorization: Bearer {REDACTION_MARKER}\n"
        )
    );
}

#[test]
fn heuristic_secret_detects_connection_strings_and_wallet_phrases_alone() {
    let connection = "mongodb://reader:pw@db.internal/app";
    assert_eq!(
        heuristic_finding_ranges(connection),
        vec![range_of(connection, "pw")]
    );
    assert!(heuristic_secret(connection));
    // Public BIP-39 zero-entropy test vector.
    let phrase = format!("{}about", "abandon ".repeat(11));
    assert_eq!(heuristic_finding_ranges(&phrase), vec![0..phrase.len()]);
    assert!(heuristic_secret(&phrase));
}

#[test]
fn protected_json_accepts_benign_schemas() {
    let redactor = Redactor::new(&[]);
    for raw in [
        r#"{"type":"object","properties":{"name":{"type":"string"}},"required":["name"]}"#,
        r#"["string","number"]"#,
        r#"[[["nested"]],{"items":["a","b"]}]"#,
        "[]",
        "{}",
        "1",
    ] {
        assert!(protected_json_is_safe(&redactor, raw, true), "{raw}");
        assert!(protected_json_is_safe(&redactor, raw, false), "{raw}");
    }
}

#[test]
fn protected_json_refuses_secrets_inside_arrays_and_sensitive_members() {
    let redactor = Redactor::new(&[]);
    let token = prefixed("sk-", 24);
    for raw in [
        format!(r#"{{"enum":["{token}"]}}"#),
        format!(r#"["{token}"]"#),
        format!(r#"[["ok"],["{token}"]]"#),
        r#"{"password":"opaque-value-123"}"#.to_owned(),
        r#"{"type":"object","client_secret":"opaque-value-123"}"#.to_owned(),
        format!(r#"{{"{token}":1}}"#),
        "not json".to_owned(),
    ] {
        assert!(!protected_json_is_safe(&redactor, &raw, false), "{raw}");
    }
    assert!(protected_json_is_safe(
        &redactor,
        r#"{"password":"redacted","query":"opaque-value-123"}"#,
        false
    ));
}

#[test]
fn structural_enum_checks_inspect_only_other_values() {
    use otto_core::model::{FinishReason, Role};
    let redactor = Redactor::new(&[]);
    let token = prefixed("sk-", 24);
    assert!(!finish_reason_is_safe(
        &redactor,
        &FinishReason::Other(token.clone()),
        false
    ));
    assert!(finish_reason_is_safe(
        &redactor,
        &FinishReason::Other("end_turn".into()),
        false
    ));
    assert!(finish_reason_is_safe(&redactor, &FinishReason::Stop, true));
    assert!(finish_reason_is_safe(
        &redactor,
        &FinishReason::ToolCalls,
        true
    ));
    assert!(!role_is_safe(&redactor, &Role::Other(token.clone()), false));
    assert!(role_is_safe(
        &redactor,
        &Role::Other("developer".into()),
        false
    ));
    assert!(role_is_safe(&redactor, &Role::User, true));
    assert!(!block_type_is_safe(
        &redactor,
        &BlockType::Other(token),
        false
    ));
    assert!(block_type_is_safe(
        &redactor,
        &BlockType::Other("thinking".into()),
        false
    ));
    assert!(block_type_is_safe(&redactor, &BlockType::Text, true));
}
