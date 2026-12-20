//! The JSON schema of one turn event.
//!
//! [`WireEvent`] is written to the session event log by `otto-session` and to
//! the `otto serve` SSE stream by `otto-http-server`. The attached terminal
//! client, the HTTP client and the ACP attach relay deserialize the same
//! type. The crate is I/O-free: no clock, filesystem, network or process
//! access.

use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;

use otto_agent::events::{CompactionPlan, CompactionResult, Event};
use otto_core::model::{EffectCertainty, OperationDisposition, OperationStopReason, Usage};

fn is_empty(value: &str) -> bool {
    value.is_empty()
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// A submitted prompt or delivered in-turn user guidance.
pub const USER_MESSAGE: &str = "user_message";
/// The last frame of every turn.
pub const TURN_END: &str = "turn_end";
/// The `turn_end` status that event-log recovery writes for a turn whose
/// process stopped before it finished. The turn itself never produces it.
pub const TURN_END_INTERRUPTED: &str = "interrupted";
/// A serve turn waits for a decision on one elevated Bash command.
pub const APPROVAL_REQUESTED: &str = "approval_requested";
/// The decision on an `approval_requested` frame: `allow`, `deny` or `timeout`.
pub const APPROVAL_DECIDED: &str = "approval_decided";

/// `tool_call_finished`'s payload.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WireToolResult {
    #[serde(default)]
    pub content: String,
    #[serde(default)]
    pub is_error: bool,
    #[serde(default, skip_serializing_if = "is_empty")]
    pub operation_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disposition: Option<OperationDisposition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effect_certainty: Option<EffectCertainty>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_reason: Option<OperationStopReason>,
}

/// `compaction_started` and `compaction_completed`'s payload.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WireCompaction {
    #[serde(default, skip_serializing_if = "is_empty")]
    pub checkpoint_id: String,
    #[serde(default)]
    pub reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokens_before: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_tokens_after: Option<i64>,
    #[serde(default)]
    pub automatic: bool,
    /// Present only when the compaction call reported usage.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<Usage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cached_input_tokens_present: Option<bool>,
    #[serde(default)]
    pub noop: bool,
}

/// `compaction_planned`'s payload.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WirePlan {
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub automatic: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokens_before: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_tokens_after: Option<i64>,
    #[serde(default)]
    pub summarized_messages: usize,
    #[serde(default)]
    pub retained_messages: usize,
    #[serde(default)]
    pub mode: String,
}

/// `provider_retry`'s payload.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WireRetry {
    #[serde(default)]
    pub attempt: u32,
    #[serde(default)]
    pub max_attempts: u32,
    #[serde(default)]
    pub delay_ms: u64,
    #[serde(default)]
    pub reason: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub interrupted_output: bool,
}

/// One event as it crosses the HTTP boundary.
///
/// `tool_args` stays a [`RawValue`] so provider argument JSON reaches the
/// browser with its key order and number literals unchanged.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WireEvent {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval: Option<otto_core::approval::Request>,
    #[serde(rename = "type")]
    pub event_type: String,
    #[serde(default, skip_serializing_if = "is_empty")]
    pub turn_id: String,
    #[serde(default, skip_serializing_if = "is_empty")]
    pub task_id: String,
    #[serde(default, skip_serializing_if = "is_empty")]
    pub text: String,
    #[serde(default, skip_serializing_if = "is_empty")]
    pub tool_name: String,
    #[serde(default, skip_serializing_if = "is_empty")]
    pub tool_call_id: String,
    #[serde(default, skip_serializing_if = "is_empty")]
    pub operation_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attempt: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_args: Option<Box<RawValue>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<WireToolResult>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<Usage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage_present: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cached_input_tokens_present: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compaction: Option<WireCompaction>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<WirePlan>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry: Option<WireRetry>,
    /// `plan_updated`: the whole session plan, empty when it was cleared.
    /// Named `steps` because `plan` is the compaction plan.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steps: Option<Vec<otto_transcript::PlanStep>>,
    #[serde(default, skip_serializing_if = "is_empty")]
    pub error: String,
    /// `user_message`: an image was attached. The image data is not repeated.
    #[serde(default, skip_serializing_if = "is_false")]
    pub image: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub input_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_provenance: Option<otto_core::model::InputProvenance>,
    /// `turn_end`: `ok`, `error`, `canceled` or `interrupted`.
    #[serde(default, skip_serializing_if = "is_empty")]
    pub status: String,
    #[serde(default, skip_serializing_if = "is_empty")]
    pub approval_id: String,
    #[serde(default, skip_serializing_if = "is_empty")]
    pub command: String,
    #[serde(default, skip_serializing_if = "is_empty")]
    pub justification: String,
    /// `approval_requested`: persistent sandbox read grant; empty for elevation.
    #[serde(default, skip_serializing_if = "is_empty")]
    pub read_path: String,
    /// `approval_decided`: `allow`, `deny` or `timeout`.
    #[serde(default, skip_serializing_if = "is_empty")]
    pub decision: String,
    /// `step_interrupted`: the number of queued guidance messages delivered
    /// after the interrupted step.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queued_guidance: Option<u32>,
}

impl WireEvent {
    /// `user_message`: submitted prompt text or delivered in-turn user guidance.
    pub fn user_message(text: &str, image: bool) -> Self {
        Self {
            event_type: USER_MESSAGE.to_string(),
            text: text.to_string(),
            image,
            ..Self::default()
        }
    }

    /// `turn_end`: the terminal status; `error` is empty unless `status` is
    /// `error`.
    pub fn turn_end(status: &str, error: &str) -> Self {
        Self {
            event_type: TURN_END.to_string(),
            status: status.to_string(),
            error: error.to_string(),
            ..Self::default()
        }
    }

    /// `approval_requested`: the turn waits for a decision on `command`.
    pub fn approval_requested(
        approval_id: &str,
        tool_call_id: &str,
        command: &str,
        justification: &str,
    ) -> Self {
        Self {
            event_type: APPROVAL_REQUESTED.to_string(),
            approval_id: approval_id.to_string(),
            tool_call_id: tool_call_id.to_string(),
            command: command.to_string(),
            justification: justification.to_string(),
            ..Self::default()
        }
    }

    /// `approval_decided`: `decision` is `allow`, `deny` or `timeout`.
    pub fn approval_decided(approval_id: &str, decision: &str) -> Self {
        Self {
            event_type: APPROVAL_DECIDED.to_string(),
            approval_id: approval_id.to_string(),
            decision: decision.to_string(),
            ..Self::default()
        }
    }
}

impl PartialEq for WireEvent {
    /// `tool_args` compares by raw JSON text, since [`RawValue`] has no
    /// `PartialEq`.
    fn eq(&self, other: &Self) -> bool {
        self.approval == other.approval
            && self.event_type == other.event_type
            && self.turn_id == other.turn_id
            && self.task_id == other.task_id
            && self.text == other.text
            && self.tool_name == other.tool_name
            && self.tool_call_id == other.tool_call_id
            && self.operation_id == other.operation_id
            && self.attempt == other.attempt
            && self.tool_args.as_ref().map(|raw| raw.get())
                == other.tool_args.as_ref().map(|raw| raw.get())
            && self.result == other.result
            && self.usage == other.usage
            && self.usage_present == other.usage_present
            && self.cached_input_tokens_present == other.cached_input_tokens_present
            && self.compaction == other.compaction
            && self.plan == other.plan
            && self.retry == other.retry
            && self.error == other.error
            && self.image == other.image
            && self.status == other.status
            && self.approval_id == other.approval_id
            && self.command == other.command
            && self.justification == other.justification
            && self.decision == other.decision
            && self.queued_guidance == other.queued_guidance
    }
}

impl Eq for WireEvent {}

/// Converts an agent event to its wire form. Every nested value is rebuilt,
/// so the result borrows nothing from `event`.
pub fn to_wire(event: &Event) -> WireEvent {
    let mut wire = WireEvent {
        event_type: event.name().to_string(),
        ..WireEvent::default()
    };
    match event {
        Event::ApprovalChanged { request } => {
            wire.approval = Some((**request).clone());
            wire.approval_id = request.id.clone();
        }
        Event::TextDelta { text } | Event::ReasoningDelta { text } => wire.text = text.clone(),
        Event::ToolCallStarted {
            operation_id,
            attempt,
            tool_name,
            tool_call_id,
            arguments,
        } => {
            wire.operation_id = operation_id.to_string();
            wire.attempt = Some(*attempt);
            wire.tool_name = tool_name.clone();
            wire.tool_call_id = tool_call_id.clone();
            wire.tool_args = tool_args_raw(arguments);
        }
        Event::ToolCallFinished {
            operation_id,
            attempt,
            tool_name,
            tool_call_id,
            result,
            outcome,
        } => {
            wire.operation_id = operation_id.to_string();
            wire.attempt = Some(*attempt);
            wire.tool_name = tool_name.clone();
            wire.tool_call_id = tool_call_id.clone();
            wire.result = Some(WireToolResult {
                content: result.content.clone(),
                is_error: result.is_error,
                operation_id: operation_id.to_string(),
                disposition: Some(outcome.disposition),
                effect_certainty: Some(outcome.effect_certainty),
                stop_reason: outcome.stop_reason,
            });
        }
        Event::ProviderUsage {
            usage,
            present,
            cached_input_tokens_present,
        } => {
            wire.usage = Some(*usage);
            wire.usage_present = Some(*present);
            wire.cached_input_tokens_present = (*present).then_some(*cached_input_tokens_present);
        }
        Event::Notification {
            kind: Some(otto_core::inbox::NotificationKind::UserMessage),
            text,
            input_id,
            input_provenance,
            ..
        } => {
            let mut user = WireEvent::user_message(text, false);
            user.input_id = input_id.clone();
            user.input_provenance = *input_provenance;
            return user;
        }
        Event::Notification {
            kind: _,
            task_id,
            text,
            usage,
            present,
            cached_input_tokens_present,
            ..
        } => {
            wire.task_id = task_id.clone();
            wire.text = text.clone();
            wire.usage = Some(*usage);
            wire.usage_present = Some(*present);
            wire.cached_input_tokens_present = (*present).then_some(*cached_input_tokens_present);
        }
        Event::CompactionStarted { compaction } | Event::CompactionCompleted { compaction } => {
            wire.compaction = Some(to_wire_compaction(compaction));
        }
        Event::CompactionPlanned { plan } => wire.plan = Some(to_wire_plan(plan)),
        Event::PlanUpdated { steps } => wire.steps = Some(steps.clone()),
        Event::StepInterrupted { guidance } => {
            wire.queued_guidance = Some(u32::try_from(*guidance).unwrap_or(u32::MAX));
        }
        Event::ProviderRetry {
            operation_id,
            attempt,
            max_attempts,
            delay,
            reason,
            interrupted_output,
        } => {
            wire.operation_id = operation_id.to_string();
            wire.attempt = Some(*attempt);
            wire.retry = Some(WireRetry {
                attempt: *attempt,
                max_attempts: *max_attempts,
                delay_ms: u64::try_from(delay.as_millis()).unwrap_or(u64::MAX),
                reason: reason.clone(),
                interrupted_output: *interrupted_output,
            });
        }
        Event::CompactionWarning { message }
        | Event::MemoryWarning { message }
        | Event::AgentError { message } => wire.error = message.clone(),
        Event::AgentStarted | Event::AgentFinished | Event::ProviderApiCall { .. } => {}
    }
    wire
}

/// Passes valid JSON through unchanged and JSON-quotes anything else, so the
/// browser always receives parseable arguments. Empty text carries nothing.
pub fn tool_args_raw(args: &str) -> Option<Box<RawValue>> {
    if args.is_empty() {
        return None;
    }
    if let Ok(raw) = RawValue::from_string(args.to_string()) {
        return Some(raw);
    }
    let quoted = serde_json::to_string(args).ok()?;
    RawValue::from_string(quoted).ok()
}

pub fn to_wire_compaction(result: &CompactionResult) -> WireCompaction {
    WireCompaction {
        checkpoint_id: result.checkpoint_id.clone(),
        reason: result.reason.name().to_string(),
        tokens_before: result.tokens_before,
        estimated_tokens_after: result.estimated_tokens_after,
        automatic: result.automatic,
        usage: result.usage_present.then_some(result.usage),
        cached_input_tokens_present: result
            .usage_present
            .then_some(result.cached_input_tokens_present),
        noop: result.noop,
    }
}

pub fn to_wire_plan(plan: &CompactionPlan) -> WirePlan {
    WirePlan {
        reason: plan.reason.name().to_string(),
        automatic: plan.automatic,
        tokens_before: plan.tokens_before,
        estimated_tokens_after: plan.estimated_tokens_after,
        summarized_messages: plan.summarized_messages,
        retained_messages: plan.retained_messages,
        mode: plan.mode.name().to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use otto_agent::events::{ApiStatus, CompactionMode, CompactionReason};
    use otto_core::model::{EffectCertainty, OperationDisposition, OperationId, OperationOutcome};
    use otto_core::tool::ToolResult;

    fn operation_id() -> OperationId {
        OperationId::new("op_test").expect("operation id")
    }

    fn completed_error() -> OperationOutcome {
        OperationOutcome {
            disposition: OperationDisposition::Error,
            effect_certainty: EffectCertainty::Completed,
            stop_reason: None,
        }
    }

    fn json(event: &Event) -> String {
        serde_json::to_string(&to_wire(event)).expect("wire event serializes")
    }

    #[test]
    fn text_delta_carries_only_the_text() {
        assert_eq!(
            json(&Event::TextDelta { text: "hi".into() }),
            r#"{"type":"text_delta","text":"hi"}"#
        );
    }

    #[test]
    fn tool_call_started_passes_valid_argument_json_through() {
        assert_eq!(
            json(&Event::ToolCallStarted {
                operation_id: operation_id(),
                attempt: 1,
                tool_name: "bash".into(),
                tool_call_id: "c1".into(),
                arguments: r#"{"b":1,"a":2}"#.into(),
            }),
            r#"{"type":"tool_call_started","tool_name":"bash","tool_call_id":"c1","operation_id":"op_test","attempt":1,"tool_args":{"b":1,"a":2}}"#
        );
    }

    #[test]
    fn tool_call_started_quotes_arguments_that_are_not_json() {
        assert_eq!(
            json(&Event::ToolCallStarted {
                operation_id: operation_id(),
                attempt: 1,
                tool_name: "bash".into(),
                tool_call_id: "c1".into(),
                arguments: "not json".into(),
            }),
            r#"{"type":"tool_call_started","tool_name":"bash","tool_call_id":"c1","operation_id":"op_test","attempt":1,"tool_args":"not json"}"#
        );
    }

    #[test]
    fn empty_arguments_carry_no_tool_args_field() {
        assert!(tool_args_raw("").is_none());
    }

    #[test]
    fn tool_call_finished_carries_the_result() {
        assert_eq!(
            json(&Event::ToolCallFinished {
                operation_id: operation_id(),
                attempt: 1,
                tool_name: "read".into(),
                tool_call_id: "c2".into(),
                result: ToolResult {
                    content: "x".into(),
                    persisted: None,
                    is_error: true,
                    outcome_override: None,
                },
                outcome: completed_error(),
            }),
            concat!(
                r#"{"type":"tool_call_finished","tool_name":"read","tool_call_id":"c2","#,
                r#""operation_id":"op_test","attempt":1,"result":{"content":"x","is_error":true,"#,
                r#""operation_id":"op_test","disposition":"error","#,
                r#""effect_certainty":"completed"}}"#,
            )
        );
    }

    #[test]
    fn provider_usage_always_carries_usage_and_the_present_flag() {
        assert_eq!(
            json(&Event::ProviderUsage {
                usage: Usage::default(),
                present: false,
                cached_input_tokens_present: false,
            }),
            r#"{"type":"provider_usage","usage":{"input_tokens":0,"output_tokens":0},"usage_present":false}"#
        );
    }

    #[test]
    fn delivered_guidance_is_a_user_message_not_a_system_notification() {
        assert_eq!(
            json(&Event::Notification {
                input_id: String::new(),
                input_provenance: None,
                kind: Some(otto_core::inbox::NotificationKind::UserMessage),
                task_id: String::new(),
                text: "我发的 queued input 又看不到了".into(),
                usage: Usage::default(),
                present: false,
                cached_input_tokens_present: false,
            }),
            r#"{"type":"user_message","text":"我发的 queued input 又看不到了"}"#
        );
    }

    #[test]
    fn notification_carries_task_id_text_usage_and_cache_breakdown_presence() {
        assert_eq!(
            json(&Event::Notification {
                input_id: String::new(),
                input_provenance: None,
                kind: None,
                task_id: "t1".into(),
                text: "done".into(),
                usage: Usage {
                    input_tokens: 5,
                    output_tokens: 2,
                    cached_input_tokens: 4,
                    ..Default::default()
                },
                present: true,
                cached_input_tokens_present: true,
            }),
            r#"{"type":"notification","task_id":"t1","text":"done","usage":{"input_tokens":5,"output_tokens":2,"cached_input_tokens":4},"usage_present":true,"cached_input_tokens_present":true}"#
        );
    }

    #[test]
    fn a_notification_without_usage_reports_no_cache_breakdown() {
        assert_eq!(
            json(&Event::Notification {
                input_id: String::new(),
                input_provenance: None,
                kind: None,
                task_id: "t1".into(),
                text: "done".into(),
                usage: Usage::default(),
                present: false,
                cached_input_tokens_present: true,
            }),
            r#"{"type":"notification","task_id":"t1","text":"done","usage":{"input_tokens":0,"output_tokens":0},"usage_present":false}"#
        );
    }

    #[test]
    fn compaction_omits_usage_when_not_present() {
        let compaction = CompactionResult {
            checkpoint_id: "m9".into(),
            reason: CompactionReason::Threshold,
            tokens_before: Some(900),
            estimated_tokens_after: Some(300),
            automatic: true,
            usage: Usage::default(),
            usage_present: false,
            cached_input_tokens_present: false,
            noop: false,
        };
        assert_eq!(
            json(&Event::CompactionCompleted { compaction }),
            r#"{"type":"compaction_completed","compaction":{"checkpoint_id":"m9","reason":"threshold","tokens_before":900,"estimated_tokens_after":300,"automatic":true,"noop":false}}"#
        );
    }

    #[test]
    fn compaction_planned_carries_the_plan() {
        assert_eq!(
            json(&Event::CompactionPlanned {
                plan: CompactionPlan {
                    reason: CompactionReason::Overflow,
                    automatic: false,
                    tokens_before: Some(10),
                    estimated_tokens_after: Some(4),
                    summarized_messages: 3,
                    retained_messages: 2,
                    mode: CompactionMode::SplitTurn,
                },
            }),
            concat!(
                r#"{"type":"compaction_planned","plan":{"reason":"overflow","automatic":false,"#,
                r#""tokens_before":10,"estimated_tokens_after":4,"summarized_messages":3,"#,
                r#""retained_messages":2,"mode":"split-turn"}}"#,
            )
        );
    }

    #[test]
    fn warnings_and_errors_land_in_the_error_field() {
        for event in [
            Event::CompactionWarning {
                message: "w".into(),
            },
            Event::MemoryWarning {
                message: "w".into(),
            },
            Event::AgentError {
                message: "w".into(),
            },
        ] {
            let name = event.name();
            assert_eq!(json(&event), format!(r#"{{"type":"{name}","error":"w"}}"#));
        }
    }

    #[test]
    fn session_frames_carry_their_fields() {
        let encode = |event: &WireEvent| serde_json::to_string(event).expect("serializes");
        assert_eq!(
            encode(&WireEvent::user_message("hi", true)),
            r#"{"type":"user_message","text":"hi","image":true}"#
        );
        assert_eq!(
            encode(&WireEvent::user_message("hi", false)),
            r#"{"type":"user_message","text":"hi"}"#
        );
        assert_eq!(
            encode(&WireEvent::turn_end("error", "boom")),
            r#"{"type":"turn_end","error":"boom","status":"error"}"#
        );
        assert_eq!(
            encode(&WireEvent::approval_requested("a1", "c1", "ls", "why")),
            r#"{"type":"approval_requested","tool_call_id":"c1","approval_id":"a1","command":"ls","justification":"why"}"#
        );
        let decided = WireEvent::approval_decided("a1", "timeout");
        assert_eq!(
            encode(&decided),
            r#"{"type":"approval_decided","approval_id":"a1","decision":"timeout"}"#
        );
        let parsed: WireEvent = serde_json::from_str(&encode(&decided)).expect("parses");
        assert_eq!(parsed, decided);
    }

    #[test]
    fn provider_api_call_carries_only_its_type() {
        assert_eq!(
            json(&Event::ProviderApiCall {
                operation_id: operation_id(),
                kind: otto_agent::ProviderOperationKind::Ordinary,
                provider: "openai-compatible".into(),
                model: "gpt".into(),
                duration: std::time::Duration::from_millis(5),
                attempts: 1,
                status: ApiStatus::Ok,
                outcome: OperationOutcome {
                    disposition: OperationDisposition::Succeeded,
                    effect_certainty: EffectCertainty::Completed,
                    stop_reason: None,
                },
            }),
            r#"{"type":"provider_api_call"}"#
        );
    }
}

#[cfg(test)]
mod wire_event_eq_tests;
