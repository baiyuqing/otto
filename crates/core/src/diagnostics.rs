//! Content-free execution observations. Native hosts supply storage and clocks;
//! this interface never receives prompts, stream text, tool arguments or errors.
use crate::model::{OperationOutcome, Usage};
use crate::provider::{ProviderError, ProviderSettlement, StreamEvent};
use serde::Serialize;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Turn,
    Provider,
    Compaction,
    RemoteCompaction,
    OneShot,
    Tool,
}
#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Starting,
    Active,
    ToolOperation,
    Sending,
    Headers,
    Receiving,
    StreamingText,
    StreamingReasoning,
    StreamingTool,
    RetryWait,
}
#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorClass {
    Provider,
    ContextOverflow,
    Deadline,
    Cancelled,
    Tool,
    Agent,
}

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RetryReason {
    Transport,
    Timeout,
    Http,
    ServerOverloaded,
    ServerError,
    Other,
}

pub fn status(outcome: &OperationOutcome) -> &'static str {
    use crate::model::OperationDisposition::*;
    match outcome.disposition {
        Succeeded => "ok",
        Error => "error",
        Cancelled => "cancelled",
        DeadlineExceeded => "deadline",
        Interrupted => "interrupted",
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Finish {
    pub status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outcome: Option<OperationOutcome>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attempts: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub usage: Option<Usage>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cached_input_tokens_present: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_class: Option<ErrorClass>,
}

/// IDs and tool names are metadata; the host still validates/redacts them.
pub trait Diagnostics: Send + Sync {
    fn start(
        &self,
        kind: Kind,
        operation_id: &str,
        tool: Option<&str>,
        provider: &str,
        model: &str,
    ) -> Arc<dyn Observer>;
    fn for_task(&self, _task_id: &str) -> Option<Arc<dyn Diagnostics>> {
        None
    }
    /// A turn was stopped because it made no progress. Only the stall's
    /// kind, tool name and count are passed; arguments and results never are.
    fn turn_stalled(&self, _stall: &crate::progress::Stall) {}
    /// A turn was stopped because it reached its budget. Only the limit kind,
    /// its value, the amount used and the id of the root budget are passed.
    /// Every holder of one root that stops writes its own report, with the
    /// same `budget_id`.
    fn turn_budget_exceeded(&self, _exceeded: &crate::budget::Exceeded, _budget_id: &str) {}
    /// A wake turn was not started because the session's root budget has no
    /// tokens or no active time left. Only the root's id and the number of queued notifications
    /// are passed; notification text never is.
    fn turn_budget_wake_skipped(&self, _budget_id: &str, _pending_notifications: usize) {}
    /// A secondary goal-state write failed while settling a failed turn.
    fn goal_stop_persist_failed(&self) {}
}

/// Difference between two adjacent serialized requests for one cache key/model.
/// Item counts and lengths only; not provider tokens or a predicted cache hit.
#[derive(Debug, Copy, Clone, serde::Serialize)]
pub struct PromptPrefix {
    pub change: PrefixChange,
    pub matching_input_items: usize,
    pub matching_input_bytes: usize,
    pub input_items: usize,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PrefixChange {
    Settings,
    Instructions,
    Tools,
    Input,
    Append,
    Truncate,
    Identical,
}

pub trait PrefixSink {
    fn observe_prefix(&self, prefix: PromptPrefix);
}

/// Tool-result text at one ordinary provider handoff, grouped by tool.
/// A missing name groups unregistered tools and groups over the logging cap.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ToolResultUsage {
    pub tool: Option<String>,
    pub blocks: usize,
    pub text_bytes: usize,
    /// Blocks also present in the preceding ordinary handoff of this agent.
    pub repeated_blocks: usize,
    /// Current text lengths of those blocks, not necessarily unchanged text.
    pub repeated_text_bytes: usize,
}

/// What the transport could safely extract from a non-success HTTP response.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum HttpErrorBody {
    Classified,
    UnclassifiedJson,
    Empty,
    InvalidJson,
    TooLarge,
    Unreadable,
    Unavailable,
}

/// No raw headers or body text. Error types, codes and parameter names must
/// be local allowlist constants, never strings copied from the provider response.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct HttpFailure {
    pub status: u16,
    pub body: HttpErrorBody,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_type: Option<&'static str>,
    pub code: Option<&'static str>,
    pub param: Option<&'static str>,
    pub remote_compaction: bool,
}

/// All arguments are typed metadata. HTTP adapters may report headers and byte
/// arrival without changing model-visible stream events.
pub trait Observer: Send + Sync {
    fn prefix_sink(&self) -> Option<&dyn PrefixSink> {
        None
    }
    fn activity(&self, _phase: Phase, _bytes: usize, _http_status: Option<u16>) {}
    fn http_failure(&self, _failure: HttpFailure) {}
    fn retry(&self, _attempt: u32, _delay_ms: u64, _reason: RetryReason) {}
    fn tool_result_usage(&self, _usage: &[ToolResultUsage]) {}
    fn finish(&self, _finish: Finish) {}
    fn abandoned(&self) {}
}
pub struct Noop;
impl Observer for Noop {}

pub struct Observation {
    observer: Option<Arc<dyn Observer>>,
    finished: bool,
}
impl Observation {
    pub fn start(
        sink: Option<&Arc<dyn Diagnostics>>,
        kind: Kind,
        id: &str,
        tool: Option<&str>,
        provider: &str,
        model: &str,
    ) -> Self {
        Self {
            observer: sink.map(|sink| sink.start(kind, id, tool, provider, model)),
            finished: false,
        }
    }
    pub fn observer(&self) -> &dyn Observer {
        self.observer.as_deref().unwrap_or(&Noop)
    }
    pub fn stream(&self, event: &StreamEvent) {
        match event {
            StreamEvent::TextDelta { text } => {
                self.observer()
                    .activity(Phase::StreamingText, text.len(), None)
            }
            StreamEvent::ReasoningDelta { text } => {
                self.observer()
                    .activity(Phase::StreamingReasoning, text.len(), None)
            }
            StreamEvent::ToolCallDelta { arguments, .. } => {
                self.observer()
                    .activity(Phase::StreamingTool, arguments.len(), None)
            }
            StreamEvent::Retry {
                attempt,
                delay,
                reason,
                ..
            } => self.observer().retry(
                *attempt,
                u64::try_from(delay.as_millis()).unwrap_or(u64::MAX),
                match reason.as_str() {
                    "connection interrupted" | "request could not be sent" => {
                        RetryReason::Transport
                    }
                    "request timeout" | "model output idle timeout" => RetryReason::Timeout,
                    "transient HTTP response" => RetryReason::Http,
                    "server_is_overloaded" => RetryReason::ServerOverloaded,
                    "server_error" => RetryReason::ServerError,
                    _ => RetryReason::Other,
                },
            ),
        }
    }
    pub fn finish(&mut self, finish: Finish) {
        self.observer().finish(finish);
        self.finished = true;
    }
    pub fn provider_finished(&mut self, result: &ProviderSettlement) {
        self.finish(Finish {
            status: status(&result.outcome),
            outcome: Some(result.outcome.clone()),
            attempts: Some(result.attempts),
            usage: result
                .result
                .as_ref()
                .ok()
                .and_then(|response| response.message.usage),
            cached_input_tokens_present: result.result.as_ref().ok().and_then(|response| {
                response
                    .message
                    .usage
                    .map(|_| response.cached_input_tokens_present)
            }),
            error_class: result.result.as_ref().err().map(|error| match error {
                ProviderError::Overflow(_) => ErrorClass::ContextOverflow,
                ProviderError::DeadlineExceeded => ErrorClass::Deadline,
                ProviderError::Cancelled => ErrorClass::Cancelled,
                ProviderError::PolicyCapacityUnavailable | ProviderError::Other(_) => {
                    ErrorClass::Provider
                }
            }),
        });
    }
}
impl Drop for Observation {
    fn drop(&mut self) {
        if !self.finished {
            self.observer().abandoned();
        }
    }
}

#[cfg(test)]
#[path = "diagnostics_tests.rs"]
mod tests;
