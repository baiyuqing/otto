use std::sync::Mutex;
use std::time::Duration;

use serde_json::json;

use super::*;
use crate::model::{
    EffectCertainty, Message, OperationDisposition, OperationOutcome, OperationStopReason,
};
use crate::provider::{ContextOverflowError, Response};

/// Records every observer call as one line of text, in order.
#[derive(Default)]
struct Recorder(Mutex<Vec<String>>);

impl Recorder {
    fn lines(&self) -> Vec<String> {
        self.0.lock().unwrap().clone()
    }
    fn record(&self, line: String) {
        self.0.lock().unwrap().push(line);
    }
    fn only_finish(&self) -> serde_json::Value {
        let lines = self.lines();
        assert_eq!(lines.len(), 1, "{lines:?}");
        let text = lines[0].strip_prefix("finish ").expect("a finish record");
        serde_json::from_str(text).unwrap()
    }
}

impl Observer for Recorder {
    fn activity(&self, phase: Phase, bytes: usize, http_status: Option<u16>) {
        self.record(format!("activity {phase:?} {bytes} {http_status:?}"));
    }
    fn retry(&self, attempt: u32, delay_ms: u64, reason: RetryReason) {
        self.record(format!("retry {attempt} {delay_ms} {reason:?}"));
    }
    fn finish(&self, finish: Finish) {
        self.record(format!("finish {}", serde_json::to_value(&finish).unwrap()));
    }
    fn abandoned(&self) {
        self.record("abandoned".into());
    }
}

/// A sink whose every operation reports to one shared [`Recorder`].
struct Sink(Arc<Recorder>);

impl Diagnostics for Sink {
    fn start(
        &self,
        _kind: Kind,
        _operation_id: &str,
        _tool: Option<&str>,
        _provider: &str,
        _model: &str,
    ) -> Arc<dyn Observer> {
        self.0.clone()
    }
}

fn observation() -> (Observation, Arc<Recorder>) {
    let recorder = Arc::new(Recorder::default());
    let sink: Arc<dyn Diagnostics> = Arc::new(Sink(recorder.clone()));
    let observation = Observation::start(Some(&sink), Kind::Provider, "op-1", None, "p", "m");
    (observation, recorder)
}

fn outcome(disposition: OperationDisposition) -> OperationOutcome {
    OperationOutcome {
        disposition,
        effect_certainty: EffectCertainty::Unknown,
        stop_reason: None,
    }
}

#[test]
fn status_names_each_disposition() {
    let cases = [
        (OperationDisposition::Succeeded, "ok"),
        (OperationDisposition::Error, "error"),
        (OperationDisposition::Cancelled, "cancelled"),
        (OperationDisposition::DeadlineExceeded, "deadline"),
        (OperationDisposition::Interrupted, "interrupted"),
    ];
    for (disposition, expected) in cases {
        assert_eq!(status(&outcome(disposition)), expected);
    }
}

#[test]
fn stream_deltas_report_their_phase_and_byte_length() {
    let (mut observation, recorder) = observation();
    observation.stream(&StreamEvent::TextDelta {
        text: "héllo".into(),
    });
    observation.stream(&StreamEvent::ReasoningDelta { text: "abc".into() });
    observation.stream(&StreamEvent::ToolCallDelta {
        tool_call_id: "call-1".into(),
        tool_name: "read".into(),
        arguments: "{}".into(),
    });
    observation.finish(Finish {
        status: "ok",
        outcome: None,
        attempts: None,
        usage: None,
        cached_input_tokens_present: None,
        error_class: None,
    });
    assert_eq!(
        recorder.lines(),
        [
            "activity StreamingText 6 None",
            "activity StreamingReasoning 3 None",
            "activity StreamingTool 2 None",
            r#"finish {"status":"ok"}"#,
        ]
    );
}

#[test]
fn retry_reasons_map_to_their_class_and_the_delay_to_milliseconds() {
    let (mut observation, recorder) = observation();
    let reasons = [
        "connection interrupted",
        "request could not be sent",
        "request timeout",
        "model output idle timeout",
        "transient HTTP response",
        "server_is_overloaded",
        "server_error",
        "HTTP 400",
    ];
    for (attempt, reason) in (2..).zip(reasons) {
        observation.stream(&StreamEvent::Retry {
            attempt,
            max_attempts: 7,
            delay: Duration::from_micros(1_500_900),
            reason: reason.into(),
            interrupted_output: false,
        });
    }
    observation.finish(Finish {
        status: "error",
        outcome: None,
        attempts: None,
        usage: None,
        cached_input_tokens_present: None,
        error_class: None,
    });
    assert_eq!(
        recorder.lines(),
        [
            "retry 2 1500 Transport",
            "retry 3 1500 Transport",
            "retry 4 1500 Timeout",
            "retry 5 1500 Timeout",
            "retry 6 1500 Http",
            "retry 7 1500 ServerOverloaded",
            "retry 8 1500 ServerError",
            "retry 9 1500 Other",
            r#"finish {"status":"error"}"#,
        ]
    );
}

#[test]
fn an_unfinished_observation_reports_abandoned_on_drop() {
    let (observation, recorder) = observation();
    drop(observation);
    assert_eq!(recorder.lines(), ["abandoned"]);
}

#[test]
fn a_finished_observation_is_not_abandoned_on_drop() {
    let (mut observation, recorder) = observation();
    observation.finish(Finish {
        status: "cancelled",
        outcome: None,
        attempts: Some(2),
        usage: None,
        cached_input_tokens_present: None,
        error_class: Some(ErrorClass::Cancelled),
    });
    drop(observation);
    assert_eq!(
        recorder.only_finish(),
        json!({"attempts": 2, "error_class": "cancelled", "status": "cancelled"})
    );
}

fn finished(settlement: &ProviderSettlement) -> serde_json::Value {
    let (mut observation, recorder) = observation();
    observation.provider_finished(settlement);
    drop(observation);
    recorder.only_finish()
}

#[test]
fn provider_finished_reports_usage_of_a_success() {
    let response = Response {
        message: Message {
            usage: Some(crate::model::Usage {
                input_tokens: 10,
                output_tokens: 2,
                ..Default::default()
            }),
            ..Message::default()
        },
        cached_input_tokens_present: true,
        remote_compaction: None,
    };
    assert_eq!(
        finished(&ProviderSettlement::succeeded(response, 1)),
        json!({
            "status": "ok",
            "outcome": {"disposition": "succeeded", "effectCertainty": "completed"},
            "attempts": 1,
            "usage": {"input_tokens": 10, "output_tokens": 2},
            "cached_input_tokens_present": true,
        })
    );
}

#[test]
fn provider_finished_classifies_each_error() {
    let cases = [
        (
            ProviderError::Overflow(ContextOverflowError::default()),
            "context_overflow",
        ),
        (ProviderError::PolicyCapacityUnavailable, "provider"),
        (ProviderError::Other("transport".into()), "provider"),
    ];
    for (error, class) in cases {
        assert_eq!(
            finished(&ProviderSettlement::failed(
                error,
                3,
                EffectCertainty::Unknown
            )),
            json!({
                "status": "error",
                "outcome": {"disposition": "error", "effectCertainty": "unknown"},
                "attempts": 3,
                "error_class": class,
            })
        );
    }
    assert_eq!(
        finished(&ProviderSettlement::failed(
            ProviderError::DeadlineExceeded,
            1,
            EffectCertainty::Unknown
        )),
        json!({
            "status": "deadline",
            "outcome": {
                "disposition": "deadline_exceeded",
                "effectCertainty": "unknown",
                "stopReason": "deadline",
            },
            "attempts": 1,
            "error_class": "deadline",
        })
    );
    assert_eq!(
        finished(&ProviderSettlement::stopped(
            ProviderError::Cancelled,
            0,
            EffectCertainty::NotStarted,
            OperationStopReason::UserCancellation
        )),
        json!({
            "status": "cancelled",
            "outcome": {
                "disposition": "cancelled",
                "effectCertainty": "not_started",
                "stopReason": "user_cancellation",
            },
            "attempts": 0,
            "error_class": "cancelled",
        })
    );
}
