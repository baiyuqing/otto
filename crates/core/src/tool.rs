//! The tool execution contract.
//!
//! Ownership: call arguments are borrowed read-only for the duration of the
//! call and must not be retained or mutated. The returned [`ToolExecution`]
//! belongs to the caller.
//!
//! Concurrency and cancellation: `execute` takes `&self` and may be called
//! concurrently on a shared executor. Executors report cancellation and the
//! certainty of any externally visible effects in the typed outcome.

use crate::operation::OperationControl;
use serde_json::value::RawValue;

use crate::model::{
    EffectCertainty, OperationDisposition, OperationId, OperationOutcome, OperationStopReason,
    ToolDefinition,
};

/// The model request for one attempt of a logical tool operation.
#[derive(Debug, Clone, Copy)]
pub struct ToolCall<'a> {
    pub tool_call_id: &'a str,
    pub operation_id: &'a OperationId,
    pub name: &'a str,
    pub arguments: &'a RawValue,
    pub attempt: u32,
}

/// The model-visible result and its typed operation settlement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolExecution {
    pub result: ToolResult,
    pub outcome: OperationOutcome,
}

impl ToolExecution {
    /// A definitive normal return from a concrete tool.
    pub fn completed(mut result: ToolResult) -> Self {
        let disposition = if result.is_error {
            OperationDisposition::Error
        } else {
            OperationDisposition::Succeeded
        };
        result.outcome_override = None;
        Self {
            result,
            outcome: OperationOutcome {
                disposition,
                effect_certainty: EffectCertainty::Completed,
                stop_reason: None,
            },
        }
    }
}

/// The transcript text that replaces a live tool result. The model keeps the
/// live text for the rest of the turn; later turns see this text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersistedOverride {
    /// The durable transcript text. An empty string is an intentional empty
    /// override.
    pub text: String,
}

impl PersistedOverride {
    /// An override whose live text stays available for the whole turn.
    pub fn turn(text: impl Into<String>) -> Self {
        Self { text: text.into() }
    }
}

/// The outcome of one tool call.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ToolResult {
    /// The text delivered to the live frontend event.
    pub content: String,
    /// Replaces `content` in the durable transcript when present; `content`
    /// still reaches the frontend unchanged. `None` means the transcript holds
    /// `content`.
    pub persisted: Option<PersistedOverride>,
    pub is_error: bool,
    /// Native tools use this only when their concrete boundary can establish a
    /// more conservative effect certainty than the registry's normal mapping.
    pub outcome_override: Option<OperationOutcome>,
}

impl ToolResult {
    /// The result an executor returns for a name it does not serve.
    pub fn unknown_tool(name: &str) -> Self {
        Self {
            content: format!("unknown tool: {name}"),
            persisted: None,
            is_error: true,
            outcome_override: None,
        }
    }

    /// An error result carrying `content` as its text.
    pub fn error(content: impl Into<String>) -> Self {
        Self {
            content: content.into(),
            persisted: None,
            is_error: true,
            outcome_override: None,
        }
    }

    /// The text that belongs in the durable transcript.
    pub fn persisted_text(&self) -> &str {
        self.persisted
            .as_ref()
            .map_or(&self.content, |persisted| &persisted.text)
    }

    /// Marks an error before the effectful boundary was crossed.
    pub fn not_started(mut self) -> Self {
        self.outcome_override = Some(OperationOutcome {
            disposition: OperationDisposition::Error,
            effect_certainty: EffectCertainty::NotStarted,
            stop_reason: None,
        });
        self
    }

    /// Marks cancellation observed before dispatch.
    pub fn cancelled_not_started(mut self) -> Self {
        self.outcome_override = Some(OperationOutcome {
            disposition: OperationDisposition::Cancelled,
            effect_certainty: EffectCertainty::NotStarted,
            stop_reason: Some(OperationStopReason::UserCancellation),
        });
        self
    }

    /// Marks a deadline observed before dispatch.
    pub fn deadline_not_started(mut self) -> Self {
        self.outcome_override = Some(OperationOutcome {
            disposition: OperationDisposition::DeadlineExceeded,
            effect_certainty: EffectCertainty::NotStarted,
            stop_reason: Some(OperationStopReason::Deadline),
        });
        self
    }

    /// Marks cancellation after dispatch, when effects cannot be established.
    pub fn cancelled_unknown(mut self) -> Self {
        self.outcome_override = Some(OperationOutcome {
            disposition: OperationDisposition::Cancelled,
            effect_certainty: EffectCertainty::Unknown,
            stop_reason: Some(OperationStopReason::UserCancellation),
        });
        self
    }

    /// Marks a deadline after dispatch, when effects cannot be established.
    pub fn deadline_unknown(mut self) -> Self {
        self.outcome_override = Some(OperationOutcome {
            disposition: OperationDisposition::DeadlineExceeded,
            effect_certainty: EffectCertainty::Unknown,
            stop_reason: Some(OperationStopReason::Deadline),
        });
        self
    }

    /// Marks a lost transport after dispatch, when effects cannot be established.
    pub fn transport_unknown(mut self) -> Self {
        self.outcome_override = Some(OperationOutcome {
            disposition: OperationDisposition::Error,
            effect_certainty: EffectCertainty::Unknown,
            stop_reason: None,
        });
        self
    }
}

/// A check run around every tool call of an executor. `before` can refuse
/// the call before the tool runs, `after` can flag a call that ran but whose
/// effects the caller should not trust. `after` receives the retry safety the
/// tool declares, so a guard can skip work that only a call with effects
/// needs. Both return operator-facing text on failure.
pub trait CallGuard: Send + Sync {
    fn before(&self) -> Result<(), String>;
    fn after(&self, retry_safety: crate::model::RetrySafety) -> Result<(), String>;
}

/// Runs the tools the model may call.
#[async_trait::async_trait]
pub trait ToolExecutor {
    /// The schemas advertised to the provider, in a stable order.
    fn definitions(&self) -> Vec<ToolDefinition>;

    /// The declared base retry safety of `name`, recorded with each attempt.
    /// The default is `NonIdempotent`, so an executor opts in per tool.
    fn retry_safety(&self, _name: &str) -> crate::model::RetrySafety {
        crate::model::RetrySafety::NonIdempotent
    }

    /// Whether a call to `name` that process loss left without a result may
    /// be run again by the agent instead of being settled as interrupted:
    /// the tool is declared `RetrySafety::ReadOnly`.
    fn replayable(&self, name: &str) -> bool {
        self.retry_safety(name) == crate::model::RetrySafety::ReadOnly
    }

    /// Whether this tool forces a new provider step before later batch calls.
    fn batch_control(
        &self,
        _name: &str,
        _execution: &ToolExecution,
    ) -> crate::approval::BatchControl {
        crate::approval::BatchControl::Continue
    }

    /// Requests a safe-boundary end of this provider turn after the complete
    /// tool batch is persisted. Hosts resume via their existing mailbox wakeup.
    /// Errors, replanning, queued notifications and steering take precedence.
    fn yields_turn(&self, _name: &str, _execution: &ToolExecution) -> bool {
        false
    }

    /// Runs one attempt. A name this executor does not serve must settle as
    /// `Error + NotStarted` with [`ToolResult::unknown_tool`].
    async fn execute(&self, call: ToolCall<'_>, control: &dyn OperationControl) -> ToolExecution;
}

/// Whether a tool name is safe to write into a prompt verbatim: ASCII
/// letters, digits, `_` and `-`, at most 64 bytes.
pub fn safe_prompt_tool_name(name: &str) -> bool {
    if name.is_empty() || name.len() > 64 {
        return false;
    }
    name.bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_names_are_screened() {
        assert!(safe_prompt_tool_name("agent_status"));
        assert!(safe_prompt_tool_name("alpha-2"));
        assert!(!safe_prompt_tool_name(""));
        assert!(!safe_prompt_tool_name("a b"));
        assert!(!safe_prompt_tool_name("é"));
        assert!(safe_prompt_tool_name(&"x".repeat(64)));
        assert!(!safe_prompt_tool_name(&"x".repeat(65)));
    }

    #[test]
    fn unknown_tool_result_names_the_tool() {
        let result = ToolResult::unknown_tool("nope");
        assert_eq!(result.content, "unknown tool: nope");
        assert!(result.is_error);
        assert!(result.persisted.is_none());
        assert!(result.outcome_override.is_none());
    }

    #[test]
    fn persisted_text_prefers_the_override_including_an_empty_one() {
        let plain = ToolResult {
            content: "live".into(),
            persisted: None,
            is_error: false,
            outcome_override: None,
        };
        assert_eq!(plain.persisted_text(), "live");
        let overridden = ToolResult {
            content: "live".into(),
            persisted: Some(PersistedOverride::turn("")),
            is_error: false,
            outcome_override: None,
        };
        assert_eq!(overridden.persisted_text(), "");
    }

    #[test]
    fn error_result_carries_the_text_and_no_override() {
        assert_eq!(
            ToolResult::error("denied"),
            ToolResult {
                content: "denied".into(),
                persisted: None,
                is_error: true,
                outcome_override: None,
            }
        );
    }

    #[test]
    fn outcome_markers_keep_the_result_and_set_the_documented_outcome() {
        use EffectCertainty::{NotStarted, Unknown};
        use OperationDisposition::{Cancelled, DeadlineExceeded, Error};
        use OperationStopReason::{Deadline, UserCancellation};
        let base = || ToolResult {
            content: "partial".into(),
            persisted: Some(PersistedOverride::turn("stored")),
            is_error: true,
            outcome_override: None,
        };
        let cases = [
            (base().not_started(), Error, NotStarted, None),
            (
                base().cancelled_not_started(),
                Cancelled,
                NotStarted,
                Some(UserCancellation),
            ),
            (
                base().deadline_not_started(),
                DeadlineExceeded,
                NotStarted,
                Some(Deadline),
            ),
            (
                base().cancelled_unknown(),
                Cancelled,
                Unknown,
                Some(UserCancellation),
            ),
            (
                base().deadline_unknown(),
                DeadlineExceeded,
                Unknown,
                Some(Deadline),
            ),
            (base().transport_unknown(), Error, Unknown, None),
        ];
        for (result, disposition, effect_certainty, stop_reason) in cases {
            let outcome = OperationOutcome {
                disposition,
                effect_certainty,
                stop_reason,
            };
            outcome.validate().expect("a consistent outcome");
            assert_eq!(
                result,
                ToolResult {
                    outcome_override: Some(outcome),
                    ..base()
                }
            );
        }
    }

    /// Serves no tools; `read` is declared read-only and `put` idempotent.
    struct Declared;

    #[async_trait::async_trait]
    impl ToolExecutor for Declared {
        fn definitions(&self) -> Vec<ToolDefinition> {
            Vec::new()
        }
        fn retry_safety(&self, name: &str) -> crate::model::RetrySafety {
            match name {
                "read" => crate::model::RetrySafety::ReadOnly,
                "put" => crate::model::RetrySafety::Idempotent,
                _ => crate::model::RetrySafety::NonIdempotent,
            }
        }
        async fn execute(
            &self,
            call: ToolCall<'_>,
            _control: &dyn OperationControl,
        ) -> ToolExecution {
            let mut execution = ToolExecution::completed(ToolResult::unknown_tool(call.name));
            execution.outcome.effect_certainty = EffectCertainty::NotStarted;
            execution
        }
    }

    #[test]
    fn only_read_only_tools_are_replayable() {
        assert!(Declared.replayable("read"));
        assert!(!Declared.replayable("put"));
        assert!(!Declared.replayable("write"));
    }

    #[test]
    fn default_executor_hooks_continue_the_batch_and_keep_the_turn() {
        let execution = ToolExecution::completed(ToolResult::error("failed"));
        assert_eq!(
            Declared.batch_control("read", &execution),
            crate::approval::BatchControl::Continue
        );
        assert!(!Declared.yields_turn("read", &execution));
    }
}
