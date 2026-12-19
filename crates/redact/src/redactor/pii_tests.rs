use super::*;

const EMAIL: &str = "alice@example.com";
const PHONE: &str = "+86 138 0013 8000";
const PAYMENT_CARD: &str = "4111 1111 1111 1111";
const ID_DOCUMENT: &str = "11010519491231002X";

#[test]
fn provider_guard_replaces_supported_pii_with_stable_typed_placeholders() {
    let request = Request {
        system_prompt: format!(
            "contact {EMAIL} or {PHONE}; charge {PAYMENT_CARD}; identity {ID_DOCUMENT}"
        ),
        messages: vec![otto_core::model::Message {
            role: otto_core::model::Role::User,
            blocks: vec![otto_core::model::Block {
                block_type: BlockType::ToolCall,
                text: format!("same {EMAIL}; another bob@example.net"),
                tool_name: "send".into(),
                tool_call_id: "call-1".into(),
                arguments: Some(
                    RawValue::from_string(format!(
                        r#"{{"recipient":"{EMAIL}","phone":"{PHONE}"}}"#
                    ))
                    .expect("valid JSON"),
                ),
                ..otto_core::model::Block::default()
            }],
            ..otto_core::model::Message::default()
        }],
        ..Request::default()
    };

    let guarded = Redactor::new(&[])
        .guard_provider_request(&request)
        .expect("PII can be replaced in provider prose");
    let rendered = format!("{guarded:?}");
    for original in [EMAIL, PHONE, PAYMENT_CARD, ID_DOCUMENT, "bob@example.net"] {
        assert!(!rendered.contains(original), "retained {original}");
    }
    for placeholder in [
        "<EMAIL_1>",
        "<EMAIL_2>",
        "<PHONE_1>",
        "<PAYMENT_CARD_1>",
        "<ID_DOCUMENT_1>",
    ] {
        assert!(rendered.contains(placeholder), "missing {placeholder}");
    }
    assert_eq!(rendered.matches("<EMAIL_1>").count(), 2);
    assert_eq!(rendered.matches("<PHONE_1>").count(), 1);
    let arguments = guarded.messages[0].blocks[0]
        .arguments
        .as_ref()
        .expect("arguments")
        .get();
    let parsed: serde_json::Value = serde_json::from_str(arguments).expect("valid JSON");
    assert_eq!(parsed["recipient"], "<EMAIL_1>");
    assert_eq!(parsed["phone"], "<PHONE_1>");
}

#[test]
fn provider_guard_preserves_values_without_high_confidence_evidence() {
    let text = concat!(
        "name Alice; address 1 Main Street; local phone 13800138000; ",
        "invalid email alice@example and alice..smith@example.com; ",
        "invalid card 4111111111111112; ",
        "invalid identity 110105194912310021"
    );
    let request = Request {
        system_prompt: text.into(),
        ..Request::default()
    };
    let guarded = Redactor::new(&[])
        .guard_provider_request(&request)
        .expect("low-confidence text is preserved");
    assert_eq!(guarded.system_prompt, text);
}

#[test]
fn provider_guard_refuses_pii_in_structural_or_opaque_fields() {
    for request in [
        Request {
            model: EMAIL.into(),
            ..Request::default()
        },
        Request {
            tools: vec![otto_core::model::ToolDefinition {
                name: "send".into(),
                description: "safe".into(),
                parameters: Some(
                    RawValue::from_string(format!(r#"{{"example":"{EMAIL}"}}"#))
                        .expect("valid schema"),
                ),
            }],
            ..Request::default()
        },
        Request {
            messages: vec![otto_core::model::Message {
                role: otto_core::model::Role::Assistant,
                blocks: vec![otto_core::model::Block {
                    block_type: BlockType::ToolCall,
                    tool_name: "send".into(),
                    tool_call_id: "call-1".into(),
                    arguments: Some(
                        RawValue::from_string(format!(r#"{{"{EMAIL}":"value"}}"#))
                            .expect("valid arguments"),
                    ),
                    ..otto_core::model::Block::default()
                }],
                ..otto_core::model::Message::default()
            }],
            ..Request::default()
        },
    ] {
        assert!(matches!(
            Redactor::new(&[]).guard_provider_request(&request),
            Err(AgentError::ProviderEgressSecret)
        ));
    }
}

#[test]
fn transient_compaction_sanitization_leaves_pii_for_the_complete_request() {
    let token = ["gh", "p_", "abcdefghijkl", "mnopqrstuvwx"].concat();
    let request = Request {
        system_prompt: format!("email {EMAIL}; TOKEN={token}"),
        ..Request::default()
    };
    let guarded = Redactor::new(&[])
        .guard_provider_request_secrets_only(&request)
        .expect("transient input can be sanitized");
    assert!(guarded.system_prompt.contains(EMAIL));
    assert!(!guarded.system_prompt.contains(&token));
}

fn redact_pii(text: &str) -> String {
    super::pii::PiiRedactor::default().redact_text(text)
}

#[test]
fn overlapping_phone_and_card_candidates_produce_one_placeholder() {
    // "+4222222222222" is an international number with 13 digits and also
    // contains the 13-digit Luhn-valid Visa number 4222222222222. Only one
    // placeholder replaces the shared bytes; the phone kind sorts first.
    assert_eq!(redact_pii("call +4222222222222 now"), "call <PHONE_1> now");
}

#[test]
fn email_local_part_and_domain_length_limits() {
    // RFC 5321: a local part has at most 64 octets and a domain at most 253.
    let local_64 = "a".repeat(64);
    let local_65 = "a".repeat(65);
    let domain = |last_label: usize| {
        format!(
            "{}.{}.{}.{}.example.com",
            "b".repeat(63),
            "c".repeat(63),
            "d".repeat(63),
            "e".repeat(last_label)
        )
    };
    let domain_253 = domain(49);
    let domain_254 = domain(50);
    assert_eq!(domain_253.len(), 253);
    assert_eq!(domain_254.len(), 254);

    assert_eq!(
        redact_pii(&format!("to {local_64}@example.com")),
        "to <EMAIL_1>"
    );
    let too_long_local = format!("to {local_65}@example.com");
    assert_eq!(redact_pii(&too_long_local), too_long_local);
    assert_eq!(redact_pii(&format!("to user@{domain_253}")), "to <EMAIL_1>");
    let too_long_domain = format!("to user@{domain_254}");
    assert_eq!(redact_pii(&too_long_domain), too_long_domain);
}

#[test]
fn email_rejects_dot_placement_and_invalid_top_level_labels() {
    for text in [
        "to .alice@example.com",
        "to alice.@example.com",
        "to alice@example.c",
        "to alice@host.123",
    ] {
        assert_eq!(redact_pii(text), text, "{text}");
    }
    assert_eq!(redact_pii("to alice@host.io"), "to <EMAIL_1>");
}

#[test]
fn email_requires_a_boundary_on_each_side() {
    // An address attached to another '@' or followed by '_' is part of a
    // larger token, not a standalone email address.
    for text in ["id @alice@example.com", "id alice@example.com_x"] {
        assert_eq!(redact_pii(text), text, "{text}");
    }
    assert_eq!(redact_pii("id <alice@example.com>"), "id <<EMAIL_1>>");
}

#[test]
fn phone_requires_plus_boundary_and_e164_digit_count() {
    for text in [
        "id x+8613800138000",
        "short +1234567",
        "long +1234567890123456",
        "zero +0861380013800",
    ] {
        assert_eq!(redact_pii(text), text, "{text}");
    }
    assert_eq!(
        redact_pii("min +12345678 max +123456789012345"),
        "min <PHONE_1> max <PHONE_2>"
    );
}

#[test]
fn phone_range_excludes_trailing_separators() {
    assert_eq!(
        redact_pii("call +86 138 0013 8000. next"),
        "call <PHONE_1>. next"
    );
    assert_eq!(redact_pii("(+86 138 0013 8000) next"), "(<PHONE_1>) next");
}

#[test]
fn payment_card_boundaries_and_trailing_separators() {
    assert_eq!(
        redact_pii("4111111111111111 expires"),
        "<PAYMENT_CARD_1> expires"
    );
    let attached = "id x4111111111111111";
    assert_eq!(redact_pii(attached), attached);
    assert_eq!(
        redact_pii("card 4111 1111 1111 1111 next"),
        "card <PAYMENT_CARD_1> next"
    );
    assert_eq!(
        redact_pii("card 4111-1111-1111-1111- next"),
        "card <PAYMENT_CARD_1>- next"
    );
}

#[test]
fn payment_card_networks_by_length_and_prefix() {
    // Each number passes the Luhn checksum. Prefixes: Visa 4, American Express
    // 34/37, Mastercard 51-55 and 2221-2720, Discover 6011/644-649/65,
    // JCB 3528-3589, UnionPay 62.
    let cards = [
        "4000000000006",
        "378282246310005",
        "4111111111111111",
        "5105105105105100",
        "2221000000000009",
        "6011000000000004",
        "6440000000000005",
        "6500000000000002",
        "3528000000000007",
        "6200000000000005",
        "62000000000000000",
        "358900000000000003",
        "4000000000000000006",
        "6200000000000000000",
    ];
    let text = cards.join(", ");
    let expected = (1..=cards.len())
        .map(|index| format!("<PAYMENT_CARD_{index}>"))
        .collect::<Vec<_>>()
        .join(", ");
    assert_eq!(redact_pii(&text), expected);
}

#[test]
fn luhn_valid_numbers_outside_card_networks_are_preserved() {
    // 1000000000000008 (prefix 1) and 79927398713 (11 digits) pass the Luhn
    // checksum but match no card network length and prefix.
    let text = "ids 1000000000000008 and 79927398713";
    assert_eq!(redact_pii(text), text);
}

#[test]
fn payment_card_requires_luhn_checksum() {
    // The same network prefixes with a wrong check digit.
    let text = "cards 378282246310006 and 6011000000000005";
    assert_eq!(redact_pii(text), text);
}

#[test]
fn identity_document_requires_non_alphanumeric_neighbors() {
    for text in [&format!("id x{ID_DOCUMENT}"), &format!("id {ID_DOCUMENT}a")] {
        assert_eq!(redact_pii(text), *text, "{text}");
    }
    assert_eq!(
        redact_pii(&format!("id ({ID_DOCUMENT})")),
        "id (<ID_DOCUMENT_1>)"
    );
}
