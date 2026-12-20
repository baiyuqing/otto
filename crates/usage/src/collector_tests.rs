//! `Collector::record` mapping of provider API calls and cache-breakdown
//! flags, the operation name mappings, and the `Error` display text.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use otto_agent::{ApiStatus, CompactionResult, Event, ProviderOperationKind};
use otto_core::model::{
    EffectCertainty, OperationDisposition, OperationId, OperationOutcome, OperationStopReason,
    Usage,
};

use super::{
    ApiOperationRecord, Collector, Context, Error, Sink, Store, UsageRecord, disposition_name,
    effect_certainty_name, stop_reason_name,
};

#[derive(Default)]
struct RecordingSink {
    usage: Mutex<Vec<UsageRecord>>,
    operations: Mutex<Vec<ApiOperationRecord>>,
}

impl Sink for RecordingSink {
    fn append(&self, record: &UsageRecord) -> super::Result<()> {
        self.usage.lock().expect("usage").push(record.clone());
        Ok(())
    }

    fn append_api_operation(&self, record: &ApiOperationRecord) -> super::Result<()> {
        self.operations
            .lock()
            .expect("operations")
            .push(record.clone());
        Ok(())
    }
}

fn context() -> Context {
    Context {
        workspace: "/work".into(),
        session_id: "s1".into(),
        task_id: String::new(),
        provider: "claude".into(),
        profile: "default".into(),
        model: "model-a".into(),
    }
}

fn api_call(
    id: &str,
    attempts: u32,
    status: ApiStatus,
    disposition: OperationDisposition,
    effect_certainty: EffectCertainty,
    stop_reason: Option<OperationStopReason>,
) -> Event {
    Event::ProviderApiCall {
        operation_id: OperationId::new(id).expect("operation id"),
        kind: ProviderOperationKind::RemoteCompaction,
        provider: "event-provider".into(),
        model: "event-model".into(),
        duration: Duration::from_millis(3),
        attempts,
        status,
        outcome: OperationOutcome {
            disposition,
            effect_certainty,
            stop_reason,
        },
    }
}

#[test]
fn error_displays_a_fixed_text_without_storage_details() {
    assert_eq!(Error.to_string(), "usage store unavailable");
}

/// The strings are the serde `snake_case` names of the `otto-core` enums and
/// the values that the `provider_api_operations` CHECK constraints accept.
#[test]
fn operation_names_are_the_persisted_snake_case_values() {
    use EffectCertainty::*;
    use OperationDisposition as Disposition;
    use OperationStopReason::*;
    let dispositions = [
        (Disposition::Succeeded, "succeeded"),
        (Disposition::Error, "error"),
        (Disposition::Cancelled, "cancelled"),
        (Disposition::DeadlineExceeded, "deadline_exceeded"),
        (Disposition::Interrupted, "interrupted"),
    ];
    for (value, name) in dispositions {
        assert_eq!(disposition_name(value), name, "{value:?}");
    }
    let certainties = [
        (NotStarted, "not_started"),
        (KnownNoEffect, "known_no_effect"),
        (Completed, "completed"),
        (Unknown, "unknown"),
    ];
    for (value, name) in certainties {
        assert_eq!(effect_certainty_name(value), name, "{value:?}");
    }
    let reasons = [
        (UserCancellation, "user_cancellation"),
        (Deadline, "deadline"),
        (Shutdown, "shutdown"),
        (Migration, "migration"),
        (TransportLost, "transport_lost"),
        (ProcessLost, "process_lost"),
    ];
    for (value, name) in reasons {
        assert_eq!(stop_reason_name(value), name, "{value:?}");
    }
    let persisted = dispositions.iter().map(|(_, name)| *name);
    let persisted = persisted.chain(certainties.iter().map(|(_, name)| *name));
    for name in persisted.chain(reasons.iter().map(|(_, name)| *name)) {
        assert!(
            super::sqlite::SCHEMA.contains(&format!("'{name}'")),
            "{name}"
        );
    }
}

#[test]
fn provider_api_call_becomes_one_operation_record_with_its_classification() {
    let sink = Arc::new(RecordingSink::default());
    let collector = Collector::new(Arc::clone(&sink), context()).for_task("t7");

    collector
        .record(&api_call(
            "op-1",
            2,
            ApiStatus::Canceled,
            OperationDisposition::Cancelled,
            EffectCertainty::KnownNoEffect,
            Some(OperationStopReason::UserCancellation),
        ))
        .expect("record");

    assert!(sink.usage.lock().expect("usage").is_empty());
    let operations = sink.operations.lock().expect("operations");
    assert_eq!(operations.len(), 1);
    let record = &operations[0];
    chrono::DateTime::parse_from_rfc3339(&record.occurred_at).expect("RFC 3339 time");
    assert_eq!(
        record,
        &ApiOperationRecord {
            occurred_at: record.occurred_at.clone(),
            context: Context {
                task_id: "t7".into(),
                ..context()
            },
            operation_id: "op-1".into(),
            kind: "remote_compaction",
            mode: None,
            attempts: 2,
            status: "canceled",
            disposition: "cancelled",
            effect_certainty: "known_no_effect",
            stop_reason: Some("user_cancellation"),
        }
    );
}

#[test]
fn provider_api_calls_are_persisted_and_counted_by_classification() {
    let store = Arc::new(Store::open_in_memory().expect("store"));
    let collector = Collector::new(Arc::clone(&store), context());
    let calls = [
        api_call(
            "op-ok",
            3,
            ApiStatus::Ok,
            OperationDisposition::Succeeded,
            EffectCertainty::Completed,
            None,
        ),
        api_call(
            "op-error",
            1,
            ApiStatus::Error,
            OperationDisposition::Error,
            EffectCertainty::Unknown,
            None,
        ),
        api_call(
            "op-cancel",
            1,
            ApiStatus::Canceled,
            OperationDisposition::Cancelled,
            EffectCertainty::KnownNoEffect,
            Some(OperationStopReason::UserCancellation),
        ),
        api_call(
            "op-deadline",
            2,
            ApiStatus::Error,
            OperationDisposition::DeadlineExceeded,
            EffectCertainty::Unknown,
            Some(OperationStopReason::Deadline),
        ),
        api_call(
            "op-shutdown",
            0,
            ApiStatus::Canceled,
            OperationDisposition::Interrupted,
            EffectCertainty::NotStarted,
            Some(OperationStopReason::Shutdown),
        ),
    ];
    for call in &calls {
        collector.record(call).expect("record");
    }

    let summary = store.summary(Some("s1")).expect("summary");
    assert_eq!(summary.usage_events, 0);
    assert_eq!(summary.logical_operations, 5);
    assert_eq!(summary.actual_attempts, 7);
    assert_eq!(summary.succeeded_operations, 1);
    assert_eq!(summary.failed_operations, 1);
    assert_eq!(summary.canceled_operations, 1);
    assert_eq!(summary.deadline_exceeded_operations, 1);
    assert_eq!(summary.interrupted_operations, 1);
    assert_eq!(summary.not_started_operations, 1);
    assert_eq!(summary.known_no_effect_operations, 1);
    assert_eq!(summary.completed_effect_operations, 1);
    assert_eq!(summary.unknown_effect_operations, 2);
}

#[test]
fn absent_provider_usage_never_claims_a_cached_breakdown() {
    let sink = Arc::new(RecordingSink::default());
    let collector = Collector::new(Arc::clone(&sink), context());
    for (present, cached_present) in [(false, true), (true, false), (true, true)] {
        collector
            .record(&Event::ProviderUsage {
                usage: Usage::default(),
                present,
                cached_input_tokens_present: cached_present,
            })
            .expect("record");
    }
    let flags: Vec<_> = sink
        .usage
        .lock()
        .expect("usage")
        .iter()
        .map(|record| {
            (
                record.kind,
                record.usage_present,
                record.cached_input_tokens_present,
            )
        })
        .collect();
    assert_eq!(
        flags,
        [
            ("provider", false, false),
            ("provider", true, false),
            ("provider", true, true)
        ]
    );
}

#[test]
fn absent_compaction_usage_never_claims_a_cached_breakdown() {
    let sink = Arc::new(RecordingSink::default());
    let collector = Collector::new(Arc::clone(&sink), context());
    for (present, cached_present) in [(false, true), (true, false), (true, true)] {
        collector
            .record(&Event::CompactionCompleted {
                compaction: CompactionResult {
                    usage_present: present,
                    cached_input_tokens_present: cached_present,
                    ..CompactionResult::default()
                },
            })
            .expect("record");
    }
    let flags: Vec<_> = sink
        .usage
        .lock()
        .expect("usage")
        .iter()
        .map(|record| {
            (
                record.kind,
                record.usage_present,
                record.cached_input_tokens_present,
            )
        })
        .collect();
    assert_eq!(
        flags,
        [
            ("compaction", false, false),
            ("compaction", true, false),
            ("compaction", true, true)
        ]
    );
}

#[test]
fn absent_usage_with_a_cached_flag_is_stored_as_an_unreported_event() {
    let store = Arc::new(Store::open_in_memory().expect("store"));
    let collector = Collector::new(Arc::clone(&store), context());
    collector
        .record(&Event::ProviderUsage {
            usage: Usage::default(),
            present: false,
            cached_input_tokens_present: true,
        })
        .expect("provider usage");
    collector
        .record(&Event::CompactionCompleted {
            compaction: CompactionResult {
                usage_present: false,
                cached_input_tokens_present: true,
                ..CompactionResult::default()
            },
        })
        .expect("compaction usage");
    let summary = store.summary(Some("s1")).expect("summary");
    assert_eq!(summary.usage_events, 2);
    assert_eq!(summary.reported_usage_events, 0);
    assert_eq!(summary.cached_input_tokens, None);
}
