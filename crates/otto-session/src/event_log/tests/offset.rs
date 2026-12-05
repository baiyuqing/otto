use super::super::{Offset, OffsetParseError};

#[test]
fn display_pads_both_fields_to_16_digits() {
    assert_eq!(
        Offset::new(2, 4096).to_string(),
        "0000000000000002_0000000000004096"
    );
    assert_eq!(
        Offset::new(0, 0).to_string(),
        "0000000000000000_0000000000000000"
    );
}

#[test]
fn parse_inverts_display_up_to_the_largest_16_digit_value() {
    for offset in [
        Offset::new(1, 0),
        Offset::new(7, 268_435_456),
        Offset::new(9_999_999_999_999_999, 9_999_999_999_999_999),
    ] {
        assert_eq!(offset.to_string().parse::<Offset>(), Ok(offset));
    }
}

#[test]
fn parse_accepts_only_the_exact_form() {
    let z = "0".repeat(16);
    let cases: Vec<(String, OffsetParseError)> = vec![
        (String::new(), OffsetParseError::Length),
        (format!("{}_{z}", "0".repeat(15)), OffsetParseError::Length),
        (format!("{z}_{}", "0".repeat(15)), OffsetParseError::Length),
        (format!("{z}_{z}0"), OffsetParseError::Length),
        (format!("{z}-{z}"), OffsetParseError::Separator),
        (format!("{z}{z}_"), OffsetParseError::Separator),
        (
            format!("{}_{}{}", "0".repeat(17), "0".repeat(15), ""),
            OffsetParseError::Separator,
        ),
        (
            format!("+{}_{z}", "0".repeat(15)),
            OffsetParseError::NonDigit,
        ),
        (
            format!("-{}_{z}", "0".repeat(15)),
            OffsetParseError::NonDigit,
        ),
        (
            format!(" {}_{z}", "0".repeat(15)),
            OffsetParseError::NonDigit,
        ),
        (
            format!("{}a_{z}", "0".repeat(15)),
            OffsetParseError::NonDigit,
        ),
        (
            format!("{z}_{}f", "0".repeat(15)),
            OffsetParseError::NonDigit,
        ),
        // A multi-byte character puts a byte boundary inside the text.
        (
            format!("\u{e9}{}_{z}", "0".repeat(14)),
            OffsetParseError::NonDigit,
        ),
    ];
    for (text, expected) in cases {
        assert_eq!(text.parse::<Offset>(), Err(expected), "{text:?}");
    }
}

#[test]
fn string_order_equals_segment_position_order_across_digit_boundaries() {
    // 9 -> 10 digits of both fields, and the largest 16-digit value.
    let values = [
        0,
        1,
        9,
        10,
        99,
        100,
        999_999_999,
        1_000_000_000,
        9_999_999_999_999_999,
    ];
    let mut offsets = Vec::new();
    for segment in values {
        for position in values {
            offsets.push(Offset::new(segment, position));
        }
    }
    for a in &offsets {
        for b in &offsets {
            let by_fields = (a.segment, a.position).cmp(&(b.segment, b.position));
            assert_eq!(a.cmp(b), by_fields, "{a} {b}");
            assert_eq!(a.to_string().cmp(&b.to_string()), by_fields, "{a} {b}");
        }
    }
}
