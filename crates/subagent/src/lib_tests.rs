use super::new_budget_id;

/// The documented shape: `bud_` followed by the 32 lowercase hex digits of
/// `otto_random::random_id`, and a fresh value on every call.
#[test]
fn a_budget_id_is_bud_followed_by_32_hex_digits() {
    let first = new_budget_id();
    let second = new_budget_id();

    let digits = first.strip_prefix("bud_").expect("the id starts with bud_");
    assert_eq!(digits.len(), 32, "{first:?}");
    assert!(
        digits
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)),
        "{first:?}"
    );
    assert_ne!(first, second);
}
