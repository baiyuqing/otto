//! Provider API operation rows: `append_operation` validation, the summary
//! and daily operation counts, and the `UsageRepository` forwarding methods.

use std::sync::Arc;

use chrono::{NaiveDate, SecondsFormat, Utc};

use super::*;
use crate::Context;

fn operation(
    id: &str,
    effect_certainty: &'static str,
    attempts: u32,
    occurred_on: NaiveDate,
) -> ApiOperationRecord {
    ApiOperationRecord {
        occurred_at: occurred_on
            .and_hms_opt(12, 0, 0)
            .expect("time")
            .and_utc()
            .to_rfc3339_opts(SecondsFormat::Nanos, true),
        context: Context {
            session_id: "ops".into(),
            provider: "claude".into(),
            ..Context::default()
        },
        operation_id: id.into(),
        kind: "ordinary",
        mode: None,
        attempts,
        status: "ok",
        disposition: "succeeded",
        effect_certainty,
        stop_reason: None,
    }
}

fn unstarted(id: &str, attempts: u32, occurred_on: NaiveDate) -> ApiOperationRecord {
    ApiOperationRecord {
        status: "canceled",
        disposition: "interrupted",
        stop_reason: Some("shutdown"),
        ..operation(id, "not_started", attempts, occurred_on)
    }
}

#[test]
fn appended_operations_are_counted_by_summary() {
    let store = Store::open_in_memory().expect("store");
    let today = Utc::now().date_naive();
    store
        .append_api_operation(&operation("op-completed", "completed", 2, today))
        .expect("completed operation");
    store
        .append_api_operation(&unstarted("op-unstarted", 0, today))
        .expect("unstarted operation with zero attempts");

    let summary = store.summary(Some("ops")).expect("summary");
    assert_eq!(
        summary,
        Summary {
            logical_operations: 2,
            actual_attempts: 2,
            succeeded_operations: 1,
            interrupted_operations: 1,
            not_started_operations: 1,
            completed_effect_operations: 1,
            ..Summary::default()
        }
    );
    assert_eq!(
        store.summary(Some("other")).expect("summary"),
        Summary::default()
    );
}

#[test]
fn operations_without_identifier_or_with_unstarted_attempts_are_rejected() {
    let store = Store::open_in_memory().expect("store");
    let today = Utc::now().date_naive();
    assert_eq!(
        store.append_api_operation(&operation("", "completed", 1, today)),
        Err(Error)
    );
    assert_eq!(
        store.append_api_operation(&unstarted("op-unstarted", 1, today)),
        Err(Error)
    );
    assert_eq!(store.summary(None).expect("summary").logical_operations, 0);
}

#[test]
fn daily_point_for_a_day_with_only_operations_keeps_its_date() {
    let store = Store::open_in_memory().expect("store");
    let today = Utc::now().date_naive();
    store
        .append_api_operation(&operation("op-only", "completed", 1, today))
        .expect("operation");

    let analysis = store.daily(2, Some("ops")).expect("daily");
    assert_eq!(analysis.daily.len(), 2);
    let with_operations: Vec<_> = analysis
        .daily
        .iter()
        .filter(|point| point.logical_operations > 0)
        .collect();
    assert_eq!(
        with_operations,
        [&DailyPoint {
            date: today.to_string(),
            logical_operations: 1,
            actual_attempts: 1,
            succeeded_operations: 1,
            completed_effect_operations: 1,
            ..DailyPoint::default()
        }]
    );
    assert_eq!(analysis.summary.logical_operations, 1);
    assert_eq!(analysis.summary.usage_events, 0);
}

#[test]
fn usage_repository_trait_object_reads_the_stored_totals() {
    let repository: Arc<dyn UsageRepository> = Arc::new(Store::open_in_memory().expect("store"));
    let today = Utc::now().date_naive();
    repository
        .append(&UsageRecord {
            occurred_at: Utc::now().to_rfc3339_opts(SecondsFormat::Nanos, true),
            context: Context {
                session_id: "ops".into(),
                ..Context::default()
            },
            kind: "provider",
            usage: Usage {
                input_tokens: 10,
                output_tokens: 4,
                cached_input_tokens: 5,
                ..Usage::default()
            },
            usage_present: true,
            cached_input_tokens_present: true,
        })
        .expect("usage");
    repository
        .append_api_operation(&operation("op-repo", "completed", 3, today))
        .expect("operation");

    let expected = Summary {
        usage_events: 1,
        reported_usage_events: 1,
        logical_operations: 1,
        actual_attempts: 3,
        succeeded_operations: 1,
        completed_effect_operations: 1,
        input_tokens: 10,
        output_tokens: 4,
        cached_input_tokens: Some(5),
        cache_hit_rate: Some(0.5),
        ..Summary::default()
    };
    assert_eq!(repository.summary(Some("ops")).expect("summary"), expected);

    let analysis = repository.daily(2, Some("ops")).expect("daily");
    assert_eq!(analysis.daily.len(), 2);
    assert_eq!(analysis.summary, expected);
    assert_eq!(
        analysis
            .daily
            .iter()
            .map(|point| point.input_tokens)
            .sum::<i64>(),
        10
    );
}
