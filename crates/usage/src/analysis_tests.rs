//! `Analysis::empty` range filling and `Analysis::total` cache and write
//! aggregation boundaries.

use chrono::{Days, NaiveDate, Utc};

use super::{Analysis, DailyPoint, Error, Summary};

/// Calls `Analysis::empty(days)` until the UTC date is the same before and
/// after the call, so the expected range cannot straddle midnight.
fn empty_with_today(days: u16) -> (Analysis, NaiveDate) {
    loop {
        let before = Utc::now().date_naive();
        let analysis = Analysis::empty(days).expect("empty analysis");
        if Utc::now().date_naive() == before {
            return (analysis, before);
        }
    }
}

fn reported_point(input: i64, cached: Option<i64>) -> DailyPoint {
    DailyPoint {
        date: "2026-01-01".into(),
        usage_events: 1,
        reported_usage_events: 1,
        input_tokens: input,
        output_tokens: 1,
        cached_input_tokens: cached,
        cache_write_input_tokens: Some(0),
        cache_write_1h_input_tokens: Some(0),
        ..DailyPoint::default()
    }
}

fn totalled(daily: Vec<DailyPoint>) -> Summary {
    let mut analysis = Analysis {
        daily,
        ..Analysis::default()
    };
    analysis.total();
    analysis.summary
}

#[test]
fn empty_analysis_lists_every_utc_day_up_to_today_with_zero_counts() {
    let (analysis, today) = empty_with_today(3);
    let expected: Vec<DailyPoint> = [2, 1, 0]
        .into_iter()
        .map(|offset| DailyPoint {
            date: today
                .checked_sub_days(Days::new(offset))
                .expect("date")
                .to_string(),
            ..DailyPoint::default()
        })
        .collect();
    assert_eq!(analysis.daily, expected);
    assert_eq!(analysis.summary, Summary::default());

    let (single, today) = empty_with_today(1);
    assert_eq!(single.daily.len(), 1);
    assert_eq!(single.daily[0].date, today.to_string());
}

#[test]
fn empty_analysis_rejects_ranges_outside_one_to_365_days() {
    assert_eq!(Analysis::empty(0), Err(Error));
    assert_eq!(Analysis::empty(366), Err(Error));
    assert_eq!(empty_with_today(365).0.daily.len(), 365);
}

#[test]
fn total_without_reported_usage_leaves_cache_and_write_totals_unknown() {
    let unreported = DailyPoint {
        date: "2026-01-01".into(),
        usage_events: 2,
        ..DailyPoint::default()
    };
    // Every cache field of the expected summary is `None`.
    assert_eq!(
        totalled(vec![unreported, DailyPoint::default()]),
        Summary {
            usage_events: 2,
            ..Summary::default()
        }
    );
}

#[test]
fn total_reported_day_without_cache_breakdown_makes_the_range_cache_unknown() {
    let summary = totalled(vec![reported_point(10, Some(5)), reported_point(30, None)]);
    assert_eq!(summary.reported_usage_events, 2);
    assert_eq!(summary.input_tokens, 40);
    assert_eq!(summary.cached_input_tokens, None);
    assert_eq!(summary.cache_hit_rate, None);
    assert_eq!(summary.cache_write_input_tokens, Some(0));
    assert_eq!(summary.cache_write_1h_input_tokens, Some(0));
}

#[test]
fn total_unreported_day_without_cache_breakdown_keeps_the_range_cache_known() {
    let unreported = DailyPoint {
        date: "2026-01-02".into(),
        usage_events: 1,
        ..DailyPoint::default()
    };
    let summary = totalled(vec![reported_point(40, Some(10)), unreported]);
    assert_eq!(summary.usage_events, 2);
    assert_eq!(summary.reported_usage_events, 1);
    assert_eq!(summary.cached_input_tokens, Some(10));
    assert_eq!(summary.cache_hit_rate, Some(0.25));
}

#[test]
fn total_reported_usage_with_zero_input_has_no_hit_rate() {
    let summary = totalled(vec![reported_point(0, Some(0))]);
    assert_eq!(summary.reported_usage_events, 1);
    assert_eq!(summary.input_tokens, 0);
    assert_eq!(summary.cached_input_tokens, Some(0));
    assert_eq!(summary.cache_hit_rate, None);
    assert_eq!(summary.cache_write_input_tokens, Some(0));
}

#[test]
fn total_sums_write_counters_only_while_every_reported_day_supplies_them() {
    let mut first = reported_point(100, Some(40));
    first.cache_write_input_tokens = Some(20);
    first.cache_write_1h_input_tokens = Some(5);
    let mut second = reported_point(50, Some(10));
    second.cache_write_input_tokens = Some(7);
    second.cache_write_1h_input_tokens = None;
    let summary = totalled(vec![first, second]);
    assert_eq!(summary.input_tokens, 150);
    assert_eq!(summary.output_tokens, 2);
    assert_eq!(summary.cached_input_tokens, Some(50));
    assert_eq!(summary.cache_hit_rate, Some(50.0 / 150.0));
    assert_eq!(summary.cache_write_input_tokens, Some(27));
    assert_eq!(summary.cache_write_1h_input_tokens, None);
}
