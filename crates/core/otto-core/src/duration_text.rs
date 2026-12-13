//! The Go `time.Duration` spelling of an elapsed time.

use chrono::TimeDelta;

/// The Go `time.Duration` spelling, rounded to the second, for the whole-second
/// durations Otto prints: `"0s"`, `"42s"`, `"2m0s"`, `"1h0m0s"`.
/// Rounding is half away from zero.
pub fn round_to_seconds(delta: TimeDelta) -> String {
    let milliseconds = delta.num_milliseconds();
    let negative = milliseconds < 0;
    let total = (milliseconds.abs() + 500) / 1000;
    let (hours, minutes, seconds) = (total / 3600, (total / 60) % 60, total % 60);
    let sign = if negative && total != 0 { "-" } else { "" };
    if hours != 0 {
        format!("{sign}{hours}h{minutes}m{seconds}s")
    } else if minutes != 0 {
        format!("{sign}{minutes}m{seconds}s")
    } else {
        format!("{sign}{seconds}s")
    }
}

#[cfg(test)]
mod tests {
    use chrono::TimeDelta;

    use super::round_to_seconds;

    #[test]
    fn durations_use_the_go_spelling() {
        let seconds = |value| TimeDelta::seconds(value);
        assert_eq!(round_to_seconds(seconds(0)), "0s");
        assert_eq!(round_to_seconds(seconds(42)), "42s");
        assert_eq!(round_to_seconds(seconds(120)), "2m0s");
        assert_eq!(round_to_seconds(seconds(3600)), "1h0m0s");
        assert_eq!(round_to_seconds(seconds(-90)), "-1m30s");
    }

    #[test]
    fn rounding_is_half_away_from_zero() {
        assert_eq!(round_to_seconds(TimeDelta::milliseconds(1500)), "2s");
        assert_eq!(round_to_seconds(TimeDelta::milliseconds(1499)), "1s");
        assert_eq!(round_to_seconds(TimeDelta::milliseconds(-1500)), "-2s");
        assert_eq!(round_to_seconds(TimeDelta::milliseconds(-400)), "0s");
    }
}
