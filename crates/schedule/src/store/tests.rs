//! Error messages and item labels of the schedule port.

use super::*;

#[test]
fn create_errors_name_the_limit_or_the_store() {
    assert_eq!(
        CreateError::Limit.to_string(),
        "at most 32 scheduled items may be active for this chat or surface; \
         cancel one with schedule_cancel first"
    );
    assert_eq!(
        CreateError::Store(Error).to_string(),
        "schedule store unavailable"
    );
}

#[test]
fn a_label_is_s_followed_by_a_positive_row_id() {
    assert_eq!(parse_label("s7"), Some(7));
    assert_eq!(parse_label("s1"), Some(1));
    for label in ["s0", "s-1", "7", "s", "sx", "S7"] {
        assert_eq!(parse_label(label), None, "{label:?}");
    }
}
