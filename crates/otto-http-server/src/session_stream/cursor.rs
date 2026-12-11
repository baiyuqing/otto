//! The `Stream-Cursor` value of live responses.

use std::time::{SystemTime, UNIX_EPOCH};

/// 2024-10-09T00:00:00Z, the start of interval 0.
const EPOCH_UNIX_SECONDS: u64 = 1_728_432_000;
/// The length of one cursor interval.
const INTERVAL_SECONDS: u64 = 20;

/// The cursor of a live response: the number of the 20-second interval that
/// contains `now_unix_seconds`, counted from 2024-10-09T00:00:00Z. When the
/// request carries a `cursor` that parses as an integer and is not lower than
/// that number, the answer is one more than the request's cursor, so a
/// client that echoes the cursor never receives a lower or equal one. A
/// request cursor that does not parse is ignored.
pub(super) fn stream_cursor(now_unix_seconds: u64, requested: Option<&str>) -> u64 {
    let interval = now_unix_seconds.saturating_sub(EPOCH_UNIX_SECONDS) / INTERVAL_SECONDS;
    match requested.and_then(|text| text.parse::<u64>().ok()) {
        Some(requested) if requested >= interval => requested.saturating_add(1),
        _ => interval,
    }
}

/// The current time in whole seconds since the Unix epoch.
pub(super) fn unix_seconds_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;

    const START: u64 = EPOCH_UNIX_SECONDS;

    #[test]
    fn the_cursor_is_the_number_of_the_current_interval() {
        assert_eq!(stream_cursor(START, None), 0);
        assert_eq!(stream_cursor(START + 19, None), 0);
        assert_eq!(stream_cursor(START + 20, None), 1);
        assert_eq!(stream_cursor(START + 20 * 1000 + 7, None), 1000);
        assert_eq!(
            stream_cursor(START - 5, None),
            0,
            "a clock before the epoch"
        );
    }

    #[test]
    fn a_lower_request_cursor_yields_the_current_interval() {
        let now = START + 20 * 50;
        assert_eq!(stream_cursor(now, Some("49")), 50);
        assert_eq!(stream_cursor(now, Some("0")), 50);
    }

    #[test]
    fn an_equal_or_higher_request_cursor_yields_one_more() {
        let now = START + 20 * 50;
        assert_eq!(stream_cursor(now, Some("50")), 51);
        assert_eq!(stream_cursor(now, Some("75")), 76);
        assert_eq!(stream_cursor(now, Some(&u64::MAX.to_string())), u64::MAX);
    }

    #[test]
    fn a_request_cursor_that_is_not_an_integer_is_ignored() {
        let now = START + 20 * 50;
        for text in ["", "abc", "-1", "5.5", " 60"] {
            assert_eq!(stream_cursor(now, Some(text)), 50, "{text:?}");
        }
    }
}
