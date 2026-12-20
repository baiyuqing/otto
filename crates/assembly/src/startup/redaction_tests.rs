//! The startup redaction boundary: `StartupBoundary`, `redact_with` and
//! `merge_redactions`.

use super::*;
use otto_redact::redactor::{REDACTION_MARKER, Redactor};

fn boundary(sandbox_secrets: &[&str], complete: bool) -> StartupBoundary {
    StartupBoundary {
        sandbox_secrets: sandbox_secrets
            .iter()
            .map(|value| value.to_string())
            .collect(),
        complete,
        config: File::default(),
        environment: HashMap::new(),
        base_url: String::new(),
    }
}

#[test]
fn a_complete_startup_boundary_allows_dynamic_content_and_redacts_its_secrets() {
    let open = boundary(&["fixture-startup-secret"], true);
    assert!(open.allows_dynamic());
    assert_eq!(
        open.redact("value fixture-startup-secret end"),
        format!("value {REDACTION_MARKER} end")
    );
    assert_eq!(open.redact("no secret here"), "no secret here");
}

#[test]
fn an_incomplete_startup_boundary_renders_nothing() {
    let closed = boundary(&["fixture-startup-secret"], false);
    assert!(!closed.allows_dynamic());
    assert_eq!(closed.redact("value fixture-startup-secret end"), "");
    assert_eq!(closed.redact("no secret here"), "");
}

#[test]
fn redact_with_replaces_secrets_only_when_the_redactor_is_complete() {
    let open = Redactor::with_completeness(&["fixture-redactor-secret".to_string()], true);
    assert_eq!(
        redact_with(&open, "a fixture-redactor-secret b"),
        format!("a {REDACTION_MARKER} b")
    );
    assert_eq!(redact_with(&open, "plain diagnostic"), "plain diagnostic");

    let closed = Redactor::with_completeness(&["fixture-redactor-secret".to_string()], false);
    assert_eq!(redact_with(&closed, "plain diagnostic"), "");
}

#[test]
fn merge_redactions_keeps_both_groups_longest_first() {
    let first = vec!["fixture-first".to_string(), "shared-value".to_string()];
    let second = vec![
        "shared-value".to_string(),
        "fixture-second-value".to_string(),
    ];
    assert_eq!(
        merge_redactions(&first, &second),
        (
            vec![
                "fixture-second-value".to_string(),
                "fixture-first".to_string(),
                "shared-value".to_string(),
            ],
            true,
        )
    );
    assert_eq!(merge_redactions(&[], &[]), (Vec::new(), true));
}

/// The collector holds at most 512 distinct values
/// (`otto_redact::safetext::MAX_SECRET_VALUES`). The first value that does not
/// fit ends the merge with the values collected so far and `false`.
#[test]
fn merge_redactions_reports_the_first_overflow_as_incomplete() {
    let first: Vec<String> = (0..512)
        .map(|index| format!("fixture-{index:03}"))
        .collect();
    let second = vec!["fixture-overflow".to_string()];
    let (values, complete) = merge_redactions(&first, &second);
    assert!(!complete);
    let mut expected = first.clone();
    expected.sort();
    assert_eq!(values, expected);

    let (values, complete) = merge_redactions(&first, &[]);
    assert!(complete);
    assert_eq!(values, expected);
}
