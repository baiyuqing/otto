//! Tests for `impl PartialEq for WireEvent`: each compared field decides
//! equality on its own, and `tool_args` compares by raw JSON text.
//!
//! The impl does not compare `steps`, `input_id`, `input_provenance` or
//! `read_path`, and no doc comment says whether that is intended, so these
//! tests do not assert it either way.

use otto_core::approval;
use otto_core::model::{
    EffectCertainty, InputDelivery, InputProvenance, InputSource, InputTransport,
    OperationDisposition, OperationStopReason, Usage,
};
use otto_transcript::{PlanStatus, PlanStep};
use serde_json::value::RawValue;

use super::*;

fn raw(text: &str) -> Option<Box<RawValue>> {
    Some(RawValue::from_string(text.to_string()).expect("valid JSON"))
}

fn approval_request() -> approval::Request {
    approval::Request {
        options: vec![approval::Choice {
            id: "allow".into(),
            label: "Allow".into(),
            scope: "once".into(),
        }],
        schema_version: 1,
        id: "a1".into(),
        revision: 1,
        kind: approval::Kind::Authorization,
        authority: approval::Authority::Bounded,
        scope: approval::Scope {
            workspace: "<workspace>".into(),
            session_id: "s1".into(),
            task_id: "t1".into(),
            run_id: "r1".into(),
        },
        presentation_origin: String::new(),
        subject: approval::Subject {
            tool_call_id: "c1".into(),
            source: "bash".into(),
            id: "a1".into(),
            version: "1".into(),
            details: "ls".into(),
        },
        title: "Run ls".into(),
        reason: "list files".into(),
        persistent: false,
        blocking: true,
        created_at: 10,
        expires_at: Some(20),
        state: approval::State::Pending,
        decision: None,
        application: approval::ApplicationState::NotStarted,
        application_error: String::new(),
        review: None,
    }
}

/// An event with every field set to a value other than its default.
fn base_event() -> WireEvent {
    WireEvent {
        approval: Some(approval_request()),
        event_type: "tool_call_finished".into(),
        turn_id: "turn-1".into(),
        task_id: "t1".into(),
        text: "hello".into(),
        tool_name: "bash".into(),
        tool_call_id: "c1".into(),
        operation_id: "op_1".into(),
        attempt: Some(1),
        tool_args: raw(r#"{"command":"ls"}"#),
        result: Some(WireToolResult {
            content: "out".into(),
            is_error: false,
            operation_id: "op_1".into(),
            disposition: Some(OperationDisposition::Succeeded),
            effect_certainty: Some(EffectCertainty::Completed),
            stop_reason: Some(OperationStopReason::Deadline),
        }),
        usage: Some(Usage {
            input_tokens: 5,
            output_tokens: 2,
            cached_input_tokens: 1,
            cache_write_input_tokens: Some(3),
            cache_write_1h_input_tokens: Some(1),
        }),
        usage_present: Some(true),
        cached_input_tokens_present: Some(true),
        compaction: Some(WireCompaction {
            checkpoint_id: "m9".into(),
            reason: "threshold".into(),
            tokens_before: Some(900),
            estimated_tokens_after: Some(300),
            automatic: true,
            usage: Some(Usage::default()),
            cached_input_tokens_present: Some(false),
            noop: false,
        }),
        plan: Some(WirePlan {
            reason: "overflow".into(),
            automatic: false,
            tokens_before: Some(10),
            estimated_tokens_after: Some(4),
            summarized_messages: 3,
            retained_messages: 2,
            mode: "split-turn".into(),
        }),
        retry: Some(WireRetry {
            attempt: 1,
            max_attempts: 3,
            delay_ms: 250,
            reason: "rate limited".into(),
            interrupted_output: false,
        }),
        steps: Some(vec![PlanStep {
            text: "read the file".into(),
            status: PlanStatus::InProgress,
        }]),
        error: "boom".into(),
        image: true,
        input_id: "in-1".into(),
        input_provenance: Some(InputProvenance {
            source: InputSource::Tui,
            transport: InputTransport::Local,
            delivery: InputDelivery::Queued,
            client_source: None,
        }),
        status: "ok".into(),
        approval_id: "a1".into(),
        command: "ls".into(),
        justification: "list files".into(),
        read_path: "<workspace>/docs".into(),
        decision: "allow".into(),
        queued_guidance: Some(2),
    }
}

type FieldChange = (&'static str, fn(&mut WireEvent));

/// One row per field that `eq` compares, in the order of the impl. Each
/// change alters only the named field of [`base_event`].
fn compared_field_changes() -> Vec<FieldChange> {
    vec![
        ("approval", |e| {
            e.approval.as_mut().expect("approval").revision = 2;
        }),
        ("event_type", |e| e.event_type = "tool_call_started".into()),
        ("turn_id", |e| e.turn_id = "turn-2".into()),
        ("task_id", |e| e.task_id = "t2".into()),
        ("text", |e| e.text = "hello!".into()),
        ("tool_name", |e| e.tool_name = "read".into()),
        ("tool_call_id", |e| e.tool_call_id = "c2".into()),
        ("operation_id", |e| e.operation_id = "op_2".into()),
        ("attempt", |e| e.attempt = Some(2)),
        ("tool_args", |e| e.tool_args = raw(r#"{"command":"pwd"}"#)),
        ("result", |e| {
            e.result.as_mut().expect("result").is_error = true;
        }),
        ("usage", |e| {
            e.usage.as_mut().expect("usage").output_tokens = 3;
        }),
        ("usage_present", |e| e.usage_present = Some(false)),
        ("cached_input_tokens_present", |e| {
            e.cached_input_tokens_present = Some(false);
        }),
        ("compaction", |e| {
            e.compaction.as_mut().expect("compaction").noop = true;
        }),
        ("plan", |e| {
            e.plan.as_mut().expect("plan").retained_messages = 1;
        }),
        ("retry", |e| {
            e.retry.as_mut().expect("retry").delay_ms = 500;
        }),
        ("error", |e| e.error = "bang".into()),
        ("image", |e| e.image = false),
        ("status", |e| e.status = "error".into()),
        ("approval_id", |e| e.approval_id = "a2".into()),
        ("command", |e| e.command = "pwd".into()),
        ("justification", |e| e.justification = "print dir".into()),
        ("decision", |e| e.decision = "deny".into()),
        ("queued_guidance", |e| e.queued_guidance = Some(3)),
    ]
}

#[test]
fn events_built_from_the_same_values_are_equal() {
    let base = base_event();
    assert_eq!(base, base_event());
    assert_eq!(base, base.clone());
    assert_eq!(WireEvent::default(), WireEvent::default());
}

#[test]
fn changing_one_compared_field_makes_the_events_unequal() {
    let base = base_event();
    for (field, change) in compared_field_changes() {
        let mut changed = base_event();
        change(&mut changed);
        assert!(
            base != changed,
            "events that differ only in `{field}` compared equal"
        );
        assert!(
            changed != base,
            "events that differ only in `{field}` compared equal (reversed operands)"
        );
    }
}

#[test]
fn an_event_with_every_field_set_differs_from_the_default_event() {
    assert_ne!(base_event(), WireEvent::default());
}

#[test]
fn tool_args_compare_by_raw_json_text() {
    let with_args = |text: &str| WireEvent {
        tool_args: raw(text),
        ..base_event()
    };
    assert_eq!(with_args(r#"{"a":1,"b":2}"#), with_args(r#"{"a":1,"b":2}"#));
    assert_ne!(
        with_args(r#"{"a":1,"b":2}"#),
        with_args(r#"{"b":2,"a":1}"#),
        "the same object with another key order is different raw text"
    );
    assert_ne!(
        with_args(r#"{"a":1}"#),
        with_args(r#"{"a": 1}"#),
        "the same object with other whitespace is different raw text"
    );
    assert_ne!(
        with_args("1.0"),
        with_args("1"),
        "the same number written as another literal is different raw text"
    );
    let without_args = WireEvent {
        tool_args: None,
        ..base_event()
    };
    assert_ne!(with_args("{}"), without_args);
    assert_eq!(without_args, without_args.clone());
}
