//! Best-effort credential detection without registered secret values.

use super::*;

#[test]
fn recording_redacts_unknown_credentials_and_keeps_connection_details() {
    let redactor = Redactor::new(&[]);
    let credentials = [
        (
            format!("prefix client_secret={} suffix", "opaque-value-123"),
            "opaque-value-123".to_string(),
        ),
        (
            format!("AK={}", ["LTAI", "abcdefghijklmnopqrst"].concat()),
            ["LTAI", "abcdefghijklmnopqrst"].concat(),
        ),
        (
            format!("credentials: {}", "opaque-login-value"),
            "opaque-login-value".to_string(),
        ),
        (
            format!(
                "wallet_private_key = '{}'",
                ["01234567", "89abcdef"].concat()
            ),
            "0123456789abcdef".into(),
        ),
        (
            format!("key {}", ["ASIA", "ABCDEFGHIJKLMNOP"].concat()),
            ["ASIA", "ABCDEFGHIJKLMNOP"].concat(),
        ),
        (
            "host=db.internal password='a spaced password' dbname=app".into(),
            "a spaced password".into(),
        ),
        (
            "mysql://reader:p%40ssword@db.internal/app?ssl=true".into(),
            "p%40ssword".into(),
        ),
        (
            "reader:short@tcp(db.internal:4000)/app".into(),
            "short".into(),
        ),
        (
            "https://service.invalid/path?client_secret=opaque-value-123&mode=read".into(),
            "opaque-value-123".into(),
        ),
        ("mongodb://reader:pw@db.internal/app".into(), "pw".into()),
    ];
    for (text, secret) in credentials {
        let recorded = redactor.redact_record_text(&text);
        assert!(
            !recorded.contains(&secret),
            "credential remained in recording"
        );
        assert!(
            !recorded.is_empty(),
            "ordinary surrounding content was lost"
        );
        let request = Request {
            system_prompt: text,
            ..Request::default()
        };
        let guarded = redactor.guard_provider_request(&request).expect("guarded");
        assert!(
            !guarded.system_prompt.contains(&secret),
            "credential reached provider"
        );
    }
    let url = redactor.redact_record_text("postgres://reader:pw@db.internal/app?sslmode=require");
    assert!(url.contains("reader:"));
    assert!(url.ends_with("@db.internal/app?sslmode=require"));
}

#[test]
fn recording_handles_json_escapes_basic_auth_and_multiline_keys() {
    use base64::Engine;
    let redactor = Redactor::new(&[]);
    let raw = r#"{"oauth":{"client_secret":"opaque\u002dvalue-123"},"number":9007199254740993,"enabled":true}"#;
    let recorded = redactor.redact_record_json(raw);
    let decoded: serde_json::Value = serde_json::from_str(recorded.get()).expect("valid JSON");
    assert_ne!(decoded["oauth"]["client_secret"], "opaque-value-123");
    assert_eq!(decoded["number"].as_u64(), Some(9_007_199_254_740_993));
    assert_eq!(decoded["enabled"], true);
    let authorization =
        base64::engine::general_purpose::STANDARD.encode("synthetic-user:synthetic-password");
    assert!(
        !redactor
            .redact_record_text(&format!("Authorization: Basic {authorization}"))
            .contains(&authorization)
    );
    let pem = [
        "-----BEGIN ",
        "ENCRYPTED PRIVATE KEY-----\nsynthetic-key-body\n-----END ",
        "ENCRYPTED PRIVATE KEY-----",
    ]
    .concat();
    assert!(
        !redactor
            .redact_record_text(&pem)
            .contains("synthetic-key-body")
    );
}

#[test]
fn recording_ignores_placeholders_ids_hashes_and_personal_text() {
    let redactor = Redactor::new(&[]);
    for text in [
        "client_secret=<redacted>",
        "token=your-token",
        "password=${PASSWORD}",
        "ordinary prose about credentials and wallet addresses",
        "hash=0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
        "https://service.invalid/path?mode=read",
        "Contact alice@example.com",
        "wallet_address=0x0123456789abcdef0123456789abcdef01234567",
        "{\n  \"count\": 9007199254740993, \"text\": \"ordinary text\"\n}",
    ] {
        assert_eq!(redactor.redact_record_text(text), text);
    }
}

#[test]
fn recording_detects_bip39_checksum_but_preserves_invalid_phrase() {
    let phrase = format!("{}about", "abandon ".repeat(11)); // Public BIP-39 zero-entropy test vector.
    let redactor = Redactor::new(&[]);
    assert!(
        !redactor
            .redact_record_text(&format!("phrase: {phrase}"))
            .contains(&phrase)
    );
    let invalid = "abandon ".repeat(12).trim_end().to_owned();
    assert_eq!(redactor.redact_record_text(&invalid), invalid);
    assert_eq!(wallet_secrets::finding_ranges(&phrase).len(), 1);
}

#[test]
fn recording_checks_wif_checksum_and_rejects_an_invalid_candidate() {
    use sha2::{Digest, Sha256};
    // Synthetic test material, generated locally and never used for a wallet.
    let mut payload = vec![0x80];
    payload.extend([1u8; 32]);
    payload.push(1);
    let checksum = Sha256::digest(Sha256::digest(&payload));
    payload.extend_from_slice(&checksum[..4]);
    const ALPHABET: &[u8] = b"123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";
    let mut reversed = Vec::new();
    while payload.iter().any(|byte| *byte != 0) {
        let mut remainder = 0u16;
        for byte in &mut payload {
            let dividend = remainder * 256 + u16::from(*byte);
            *byte = (dividend / 58) as u8;
            remainder = dividend % 58;
        }
        reversed.push(ALPHABET[remainder as usize]);
    }
    reversed.reverse();
    let candidate = String::from_utf8(reversed).unwrap();
    let redactor = Redactor::new(&[]);
    assert!(!redactor.redact_record_text(&candidate).contains(&candidate));
    let mut invalid = candidate.clone();
    invalid.pop();
    invalid.push(if candidate.ends_with('1') { '2' } else { '1' });
    assert_eq!(redactor.redact_record_text(&invalid), invalid);
}

#[test]
fn recording_preserves_identity_and_approval_content() {
    let redactor = Redactor::new(&[]);
    let candidate = "opaque-value-123";
    let message = otto_core::model::Message {
        id: "message-1".into(),
        blocks: vec![otto_core::model::Block {
            block_type: BlockType::ToolCall,
            tool_call_id: "call-1".into(),
            tool_name: "echo".into(),
            arguments: Some(
                RawValue::from_string(format!(r#"{{"client_secret":"{candidate}"}}"#)).unwrap(),
            ),
            ..Default::default()
        }],
        ..Default::default()
    };
    let recorded = redactor.redact_record_message(&message);
    assert_eq!(recorded.id, message.id);
    assert_eq!(recorded.blocks[0].tool_call_id, "call-1");
    assert!(
        !recorded.blocks[0]
            .arguments
            .as_ref()
            .unwrap()
            .get()
            .contains(candidate)
    );
    assert!(
        message.blocks[0]
            .arguments
            .as_ref()
            .unwrap()
            .get()
            .contains(candidate)
    );
    let mut approval = message;
    approval.blocks[0].tool_name = "request_approval".into();
    assert_eq!(redactor.redact_record_message(&approval), approval);
}

#[test]
fn unclosed_quoted_assignment_value_runs_to_end_of_text() {
    for text in [
        "password=\"opaque-value-123",
        "api_token: 'opaque-value-123",
        "client_secret = `opaque-value-123",
    ] {
        let start = text.find("opaque").unwrap();
        assert_eq!(
            credential_patterns::finding_ranges(text),
            vec![start..text.len()],
            "{text}"
        );
    }
    let text = "password=\"opaque-value-123\" next";
    let start = text.find("opaque").unwrap();
    assert_eq!(
        credential_patterns::finding_ranges(text),
        vec![start..start + "opaque-value-123".len()]
    );
}

#[test]
fn nonliteral_call_exemption_accepts_identifiers_and_refuses_numeric_literals() {
    let redactor = Redactor::new(&[]);
    for text in [
        "password = read_secret(_config_path);",
        "password = config::load(&self.path, _key);",
    ] {
        assert_eq!(redactor.redact_record_text(text), text, "{text}");
    }
    for (text, expected) in [
        (
            "password = derive(12345678);",
            format!("password = {REDACTION_MARKER};"),
        ),
        (
            "password = derive(1abcdefg);",
            format!("password = {REDACTION_MARKER};"),
        ),
        (
            "password = 9derive(name);",
            format!("password = {REDACTION_MARKER};"),
        ),
    ] {
        assert_eq!(redactor.redact_record_text(text), expected, "{text}");
    }
}

#[test]
fn recording_decodes_json_array_escapes_before_detection() {
    let redactor = Redactor::new(&[]);
    // The JSON escape \u002d decodes to '-', so the decoded string is an sk- token.
    let escaped = format!(r#"["sk\u002d{}"]"#, "a".repeat(24));
    assert_eq!(
        redactor.redact_record_text(&escaped),
        format!("[\"{REDACTION_MARKER}\"]")
    );
    let object = format!(r#"{{"note":"sk\u002d{}"}}"#, "a".repeat(24));
    assert_eq!(
        redactor.redact_record_text(&object),
        format!("{{\"note\":\"{REDACTION_MARKER}\"}}")
    );
}

/// Published BIP-39 English test vectors (entropy 0x7f.., 0x80.. and 0xff..).
const MNEMONIC_VECTORS: [&str; 6] = [
    "legal winner thank year wave sausage worth useful legal winner thank yellow",
    "letter advice cage absurd amount doctor acoustic avoid letter advice cage above",
    "zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo wrong",
    "legal winner thank year wave sausage worth useful legal winner thank year wave sausage worth useful legal winner thank year wave sausage worth title",
    "letter advice cage absurd amount doctor acoustic avoid letter advice cage absurd amount doctor acoustic avoid letter advice cage absurd amount doctor acoustic bless",
    "zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo vote",
];

#[test]
fn bip39_vectors_with_nonzero_entropy_are_detected() {
    for phrase in MNEMONIC_VECTORS {
        assert_eq!(
            wallet_secrets::finding_ranges(phrase),
            vec![0..phrase.len()],
            "{phrase}"
        );
    }
    // Changing the last word breaks the checksum.
    let broken = MNEMONIC_VECTORS[0].replace("yellow", "zoo");
    assert!(wallet_secrets::finding_ranges(&broken).is_empty());
}

#[test]
fn bip39_phrase_is_found_after_leading_wordlist_words() {
    let phrase = MNEMONIC_VECTORS[0];
    let text = format!("able acid {phrase}");
    let start = text.find(phrase).unwrap();
    assert_eq!(
        wallet_secrets::finding_ranges(&text),
        vec![start..text.len()]
    );
}

/// Base58Check encoding, written independently of the detector.
fn base58check(mut payload: Vec<u8>) -> String {
    use sha2::{Digest, Sha256};
    let checksum = Sha256::digest(Sha256::digest(&payload));
    payload.extend_from_slice(&checksum[..4]);
    const ALPHABET: &[u8] = b"123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";
    let mut reversed = Vec::new();
    while payload.iter().any(|byte| *byte != 0) {
        let mut remainder = 0u16;
        for byte in &mut payload {
            let dividend = remainder * 256 + u16::from(*byte);
            *byte = (dividend / 58) as u8;
            remainder = dividend % 58;
        }
        reversed.push(ALPHABET[remainder as usize]);
    }
    reversed.reverse();
    String::from_utf8(reversed).unwrap()
}

/// A synthetic WIF payload: version byte, 32 key bytes of 0x01 and an
/// optional compression flag. Never used for a wallet.
fn wif_payload(version: u8, flag: Option<u8>) -> Vec<u8> {
    let mut payload = vec![version];
    payload.extend([1u8; 32]);
    payload.extend(flag);
    payload
}

#[test]
fn wif_checks_version_byte_and_compression_flag() {
    for payload in [
        wif_payload(0x80, Some(1)),
        wif_payload(0xef, Some(1)),
        wif_payload(0x80, None),
    ] {
        let candidate = base58check(payload);
        assert_eq!(
            wallet_secrets::finding_ranges(&candidate),
            vec![0..candidate.len()],
            "{candidate}"
        );
    }
    for payload in [
        wif_payload(0x81, Some(1)),
        wif_payload(0x81, None),
        wif_payload(0x80, Some(2)),
        wif_payload(0x80, Some(0)),
    ] {
        let candidate = base58check(payload);
        assert!(
            candidate.starts_with(['5', 'K', 'L', '9', 'c']) && matches!(candidate.len(), 51 | 52),
            "fixture does not have the WIF candidate shape: {candidate}"
        );
        assert!(
            wallet_secrets::finding_ranges(&candidate).is_empty(),
            "{candidate}"
        );
    }
}
