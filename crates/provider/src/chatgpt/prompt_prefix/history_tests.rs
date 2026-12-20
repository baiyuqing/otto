//! Tests for the 4096-item input bound of the prompt-prefix tracker.

use super::*;

/// A request body whose `input` array holds `items` one-byte items.
fn body_with_items(items: usize) -> Vec<u8> {
    format!(
        r#"{{"instructions":"fixture","input":[{}]}}"#,
        vec!["0"; items].join(",")
    )
    .into_bytes()
}

/// 4096 input items are compared; 4097 are skipped.
#[test]
fn requests_up_to_4096_input_items_are_compared() {
    let tracker = Tracker::default();
    let at_limit = body_with_items(4096);
    assert!(tracker.compare("a", "m", &at_limit).is_none());
    let report = tracker.compare("a", "m", &at_limit).unwrap();
    assert_eq!(
        (
            report.change,
            report.matching_input_items,
            report.matching_input_bytes,
            report.input_items
        ),
        (PrefixChange::Identical, 4096, 4096, 4096)
    );

    let over = body_with_items(4097);
    assert!(tracker.compare("a", "m", &over).is_none());
    assert!(tracker.compare("a", "m", &over).is_none());
}

/// An oversize request removes the history of its own cache key and model,
/// so the next request with that key is not compared across the gap. Other
/// keys keep their history.
#[test]
fn an_oversize_request_forgets_only_its_own_history() {
    let tracker = Tracker::default();
    let body = body_with_items(2);
    assert!(tracker.compare("a", "m", &body).is_none());
    assert!(tracker.compare("b", "m", &body).is_none());

    assert!(tracker.compare("a", "m", &body_with_items(4097)).is_none());

    assert!(tracker.compare("a", "m", &body).is_none());
    assert_eq!(
        tracker.compare("b", "m", &body).unwrap().change,
        PrefixChange::Identical
    );
}
