use super::*;

#[test]
fn guard_byte_limit_is_64_kib() {
    assert_eq!(MAX_GUARD_BYTES, 65_536);
}

#[test]
fn error_kinds_have_fixed_messages() {
    assert_eq!(ErrorKind::Unavailable.message(), "memory is unavailable");
    assert_eq!(
        ErrorKind::SensitiveMemory.message(),
        "memory contains sensitive data"
    );
    assert_eq!(
        ErrorKind::InvalidRequest.message(),
        "invalid memory request"
    );
}

#[test]
fn error_display_appends_the_detail_after_the_category() {
    assert_eq!(
        Error::new(ErrorKind::Unavailable).to_string(),
        "memory is unavailable"
    );
    assert_eq!(
        invalid_request("workspace scope override").to_string(),
        "invalid memory request: workspace scope override"
    );
    assert_eq!(
        sensitive("byte limit").to_string(),
        "memory contains sensitive data: byte limit"
    );
}

#[test]
fn new_id_is_32_lowercase_hex_digits_and_random() {
    let first = new_id().expect("id");
    let second = new_id().expect("id");
    for id in [&first, &second] {
        assert_eq!(id.len(), 32, "{id}");
        assert!(
            id.bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f')),
            "{id}"
        );
    }
    // Two 128-bit random values are equal with probability 2^-128.
    assert_ne!(first, second);
}
