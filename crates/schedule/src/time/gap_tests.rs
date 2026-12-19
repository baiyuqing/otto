//! Time zones with a long daylight-saving gap, and a zone in which no local
//! time maps after the reference instant.

use chrono::offset::LocalResult;
use chrono::{FixedOffset, Offset};

use super::*;

#[derive(Clone, Copy, Debug)]
struct StubOffset(i32);

impl Offset for StubOffset {
    fn fix(&self) -> FixedOffset {
        FixedOffset::east_opt(self.0).unwrap()
    }
}

impl std::fmt::Display for StubOffset {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// UTC-05:00, except that 02:00 to 03:59 on 2026-03-08 do not exist: a
/// two-hour gap.
#[derive(Clone, Copy, Debug)]
struct TwoHourGap;

impl TimeZone for TwoHourGap {
    type Offset = StubOffset;
    fn from_offset(_: &StubOffset) -> Self {
        TwoHourGap
    }
    fn offset_from_local_date(&self, _: &NaiveDate) -> LocalResult<StubOffset> {
        LocalResult::Single(StubOffset(-5 * 3600))
    }
    fn offset_from_local_datetime(&self, local: &NaiveDateTime) -> LocalResult<StubOffset> {
        let gap = NaiveDate::from_ymd_opt(2026, 3, 8).unwrap();
        let hour = local.time().format("%H").to_string();
        if local.date() == gap && (hour == "02" || hour == "03") {
            LocalResult::None
        } else {
            LocalResult::Single(StubOffset(-5 * 3600))
        }
    }
    fn offset_from_utc_date(&self, _: &NaiveDate) -> StubOffset {
        StubOffset(-5 * 3600)
    }
    fn offset_from_utc_datetime(&self, _: &NaiveDateTime) -> StubOffset {
        StubOffset(-5 * 3600)
    }
}

#[test]
fn a_time_in_a_two_hour_gap_moves_to_the_first_valid_minute() {
    let date = NaiveDate::from_ymd_opt(2026, 3, 8).unwrap();
    let time = NaiveTime::from_hms_opt(2, 0, 0).unwrap();
    // 04:00 -05:00 is the first valid local minute after the gap.
    assert_eq!(
        local_to_utc(date, time, &TwoHourGap),
        Utc.with_ymd_and_hms(2026, 3, 8, 9, 0, 0).unwrap()
    );
}

/// Every local time maps to the same instant, 2000-01-01 00:00 UTC.
#[derive(Clone, Copy, Debug)]
struct FrozenPast;

impl TimeZone for FrozenPast {
    type Offset = StubOffset;
    fn from_offset(_: &StubOffset) -> Self {
        FrozenPast
    }
    fn offset_from_local_date(&self, _: &NaiveDate) -> LocalResult<StubOffset> {
        LocalResult::Single(StubOffset(0))
    }
    fn offset_from_local_datetime(&self, _: &NaiveDateTime) -> LocalResult<StubOffset> {
        LocalResult::Single(StubOffset(0))
    }
    fn from_local_datetime(&self, _: &NaiveDateTime) -> LocalResult<DateTime<Self>> {
        let past = NaiveDate::from_ymd_opt(2000, 1, 1)
            .unwrap()
            .and_hms_opt(0, 0, 0)
            .unwrap();
        LocalResult::Single(DateTime::from_naive_utc_and_offset(past, StubOffset(0)))
    }
    fn offset_from_utc_date(&self, _: &NaiveDate) -> StubOffset {
        StubOffset(0)
    }
    fn offset_from_utc_datetime(&self, _: &NaiveDateTime) -> StubOffset {
        StubOffset(0)
    }
}

#[test]
fn without_a_later_candidate_the_next_occurrence_is_one_day_after() {
    let after = Utc.with_ymd_and_hms(2026, 10, 2, 8, 30, 0).unwrap();
    let time = NaiveTime::from_hms_opt(8, 0, 0).unwrap();
    // No searched day yields an instant after `after`; the result must still
    // be strictly after it.
    assert_eq!(
        next_occurrence(Repeat::Daily, time, after, &FrozenPast),
        after + TimeDelta::days(1)
    );
}
