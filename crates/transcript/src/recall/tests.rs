use super::*;

fn valid_ref() -> SourceRef {
    SourceRef::for_entry("session-a", "entry-1")
}

fn claim() -> Claim {
    Claim {
        text: "The user prefers tabs.".into(),
        scope: "editor".into(),
        kind: ClaimKind::UserStatement,
        refs: vec![valid_ref()],
        supersedes: Vec::new(),
    }
}

#[test]
fn a_generated_locator_is_valid() {
    assert!(valid_ref().is_valid());
}

#[test]
fn a_locator_with_a_wrong_prefix_length_or_digit_is_invalid() {
    let hex = &valid_ref().0[3..];
    let cases = [
        format!("s2:{hex}"),
        format!("s1:{}", &hex[1..]),
        format!("s1:{hex}0"),
        format!("s1:{}A", &hex[1..]),
        format!("s1:{}g", &hex[1..]),
        String::new(),
    ];
    for locator in cases {
        assert!(!SourceRef(locator.clone()).is_valid(), "{locator:?}");
    }
}

#[test]
fn a_locator_debug_form_hides_the_hash() {
    assert_eq!(format!("{:?}", valid_ref()), "SourceRef(..)");
}

#[test]
fn a_well_formed_claim_has_a_valid_shape() {
    assert!(claim().valid_shape());
    let mut at_limits = claim();
    at_limits.text = "a".repeat(MAX_CLAIM_BYTES);
    at_limits.scope = "s".repeat(96);
    at_limits.refs = vec![valid_ref(); MAX_CLAIM_REFS];
    at_limits.supersedes = vec![valid_ref(); MAX_CLAIM_REFS];
    assert!(at_limits.valid_shape());
}

/// A rule name and an edit that breaks only that rule.
type ShapeCase = (&'static str, fn(&mut Claim));

#[test]
fn each_claim_shape_rule_rejects_on_its_own() {
    let invalid = SourceRef("s1:not-hex".into());
    let cases: [ShapeCase; 11] = [
        ("blank text", |c| c.text = "  ".into()),
        ("text over the byte limit", |c| {
            c.text = "a".repeat(MAX_CLAIM_BYTES + 1)
        }),
        ("blank scope", |c| c.scope = " ".into()),
        ("scope over 96 bytes", |c| c.scope = "s".repeat(97)),
        ("control character in text", |c| {
            c.text = "line\nbreak".into()
        }),
        ("control character in scope", |c| {
            c.scope = "tab\tscope".into()
        }),
        ("no refs", |c| c.refs.clear()),
        ("too many refs", |c| {
            c.refs = vec![SourceRef::for_entry("s", "e"); MAX_CLAIM_REFS + 1]
        }),
        ("too many supersedes", |c| {
            c.supersedes = vec![SourceRef::for_entry("s", "e"); MAX_CLAIM_REFS + 1];
        }),
        ("invalid ref", |c| {
            c.refs.push(SourceRef("s1:not-hex".into()))
        }),
        ("invalid supersedes ref", |c| {
            c.supersedes.push(SourceRef("s1:not-hex".into()))
        }),
    ];
    assert!(!invalid.is_valid());
    for (name, break_rule) in cases {
        let mut claim = claim();
        break_rule(&mut claim);
        assert!(!claim.valid_shape(), "{name}");
    }
}

#[test]
fn only_user_and_assistant_messages_are_recall_sources() {
    let role = |name: &str| {
        source_role(&PiMessage {
            role: name.into(),
            ..PiMessage::default()
        })
    };
    assert!(matches!(role("user"), Some(HistoryRole::User)));
    assert!(matches!(role("assistant"), Some(HistoryRole::Assistant)));
    for name in ["toolResult", "tool", "system", ""] {
        assert!(role(name).is_none(), "{name:?}");
    }
}
