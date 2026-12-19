//! Argo style durations: an integer number of seconds, or a number followed
//! by `ms`, `s`, `m` or `h`.

use std::time::Duration;

/// The longest accepted duration: 7 days.
pub const MAX: Duration = Duration::from_secs(7 * 24 * 3600);

pub fn parse(text: &str) -> Result<Duration, String> {
    let text = text.trim();
    let split = text
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(text.len());
    let (number, unit) = text.split_at(split);
    let invalid = || format!("invalid duration {text:?}: use a number with ms, s, m or h");
    let n: u64 = number.parse().map_err(|_| invalid())?;
    let duration = match unit {
        "" | "s" => Duration::from_secs(n),
        "ms" => Duration::from_millis(n),
        "m" => Duration::from_secs(n.checked_mul(60).ok_or_else(invalid)?),
        "h" => Duration::from_secs(n.checked_mul(3600).ok_or_else(invalid)?),
        _ => return Err(invalid()),
    };
    if duration > MAX {
        return Err(format!("duration {text:?} exceeds 7 days"));
    }
    Ok(duration)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_units_and_rejects_garbage() {
        assert_eq!(parse("30").unwrap(), Duration::from_secs(30));
        assert_eq!(parse("250ms").unwrap(), Duration::from_millis(250));
        assert_eq!(parse("2m").unwrap(), Duration::from_secs(120));
        assert_eq!(parse("1h").unwrap(), Duration::from_secs(3600));
        for bad in ["", "s", "1d", "-1s", "1.5s", "999h"] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn accepts_exactly_seven_days_and_rejects_one_second_more() {
        assert_eq!(MAX, Duration::from_secs(604_800));
        assert_eq!(parse("168h").unwrap(), Duration::from_secs(604_800));
        assert_eq!(parse("604800").unwrap(), Duration::from_secs(604_800));
        assert_eq!(
            parse("604801").unwrap_err(),
            "duration \"604801\" exceeds 7 days"
        );
        assert_eq!(
            parse("169h").unwrap_err(),
            "duration \"169h\" exceeds 7 days"
        );
    }
}
