//! Automatic compaction triggers and the turn-scoped dispatch state.
//!
//! The agent compacts on its own in three situations: before a request whose
//! estimate crosses the soft trigger, before a request that follows a long idle
//! gap with a context above half the soft trigger, and after a request the
//! provider rejected for context overflow. Each is attempted at most once per
//! turn; the first two share one attempt.
//!
//! Ownership: [`RunDispatchState`] lives for one `Agent::run` call and is
//! dropped with it, so the tool-result overlay never outlives the turn, and the
//! per-turn [`ProgressGuard`] starts every turn with no history.

use std::collections::{BTreeMap, HashMap};

use chrono::{DateTime, TimeDelta, Utc};

use crate::model::{Block, BlockType, Message, Role, zero_time};
use crate::provider::ProviderError;

use super::progress::ProgressGuard;
use super::{AgentError, CompactionSettings};

/// Proactive compaction failed, but the request still fits under the hard
/// input limit, so the turn continues uncompacted.
pub const AUTOMATIC_COMPACTION_WARNING_MESSAGE: &str = "automatic context compaction failed below the hard input limit; continuing with the original request";
/// Proactive compaction failed at or above the hard input limit, so the turn
/// cannot continue.
pub const AUTOMATIC_COMPACTION_HARD_FAILURE_MESSAGE: &str =
    "automatic context compaction failed at the hard input limit";
/// Compaction succeeded but the result is still over the hard input limit.
pub const AUTOMATIC_COMPACTION_STILL_TOO_LARGE_MESSAGE: &str =
    "compacted context still exceeds the hard input limit";
/// The turn already spent its one proactive compaction attempt and is still
/// over the hard input limit.
pub const AUTOMATIC_COMPACTION_ATTEMPT_USED_MESSAGE: &str =
    "context exceeds the hard input limit after the automatic compaction attempt";
/// Overflow recovery could not find anything safe to compact.
pub const OVERFLOW_COMPACTION_FAILURE_MESSAGE: &str =
    "context overflow recovery could not compact the current request";
/// The provider reported overflow again after the one retry.
pub const OVERFLOW_RETRY_FAILURE_MESSAGE: &str =
    "context overflow persisted after one automatic compaction retry";
/// A provider hook expanded a request beyond the configured hard input limit.
/// The hook is not run a second time automatically, because hooks may have
/// external effects.
pub const HOOK_REQUEST_TOO_LARGE_MESSAGE: &str =
    "provider hook expanded the request beyond the hard input limit";

/// Idle time after which the provider prompt cache is treated as expired.
/// ChatGPT backend sessions (2026-09-01..2026-10-08): requests after 10-20
/// minutes hit the cache as often as after 5-10 minutes (51%); after more
/// than 90 minutes, 0 of 31 hit.
pub const IDLE_CACHE_EXPIRY: TimeDelta = TimeDelta::minutes(60);

/// Whether the last model response is old enough that the prompt cache has
/// likely expired. Unset timestamps (`zero_time`, from old sessions) and a
/// clock earlier than the response report false.
pub fn idle_cache_expired(last_response: Option<DateTime<Utc>>, now: DateTime<Utc>) -> bool {
    last_response.is_some_and(|last| last != zero_time() && now - last >= IDLE_CACHE_EXPIRY)
}

/// What one `Agent::run` call carries across its provider steps.
#[derive(Debug, Default)]
pub struct RunDispatchState {
    /// Whether the proactive compaction attempt has been spent this turn.
    pub proactive_attempted: bool,
    /// The rendered memory block, prepended to every request of this turn.
    pub memory_context: String,
    /// The ids of the records `memory_context` renders.
    pub memory_record_ids: Vec<String>,
    /// The text-free references of the records `memory_context` renders,
    /// persisted once per turn as the `otto.memory_recall` entry.
    pub memory_records: Vec<crate::session::MemoryRecordRef>,
    /// The records recall returned this turn, before the per-step lifecycle
    /// filter; the filter re-renders `memory_context` from them.
    pub recalled: Vec<super::memory::Record>,
    /// The project memory file `recalled` was selected from, when the store
    /// keeps one; the filter renders the still-active project records from it.
    pub memory_project: Option<super::memory::ProjectIndex>,
    /// The ids of recalled records that at least one request of this turn
    /// carried; a later retirement of one of them yields a notice.
    pub sent_record_ids: std::collections::BTreeSet<String>,
    /// The rendered retraction notices for the next request; empty when
    /// no referenced record left the active state.
    pub retraction_context: String,
    /// Whether this turn already warned that the compaction summary in force
    /// is affected by retired records; the warning is emitted once per turn.
    pub summary_warning_sent: bool,
    /// Recall attempt budget shared across tools and steering in this run.
    pub session_recall_calls: usize,
    /// Full redacted tool text, substituted into provider requests only.
    pub tool_result_overlay: HashMap<String, String>,
    /// Excerpts available only to the next ordinary model step. They are
    /// removed by [`Self::settle_next_step_results`] when an ordinary provider
    /// step succeeds; a step that is interrupted or fails leaves them for the
    /// next ordinary step.
    pub next_step_tool_results: BTreeMap<String, String>,
    /// The limits that stop a turn making no progress. The turn loop replaces
    /// the default with the one this run's [`super::Options`] configured.
    pub progress: ProgressGuard,
    pub yield_after_batch: bool,
    pub batch_has_errors: bool,
    pub goal_correction: super::goals::GoalCorrection,
}

impl RunDispatchState {
    /// Drops the next-step excerpts after an ordinary provider step succeeded.
    pub(super) fn settle_next_step_results(&mut self) {
        self.next_step_tool_results.clear();
    }

    /// Attach pending output only to an ordinary request, reporting any excerpt
    /// that had to be carried as context because its tool result was compacted.
    pub(super) fn apply_next_step_results(
        &self,
        messages: &mut Vec<Message>,
    ) -> crate::diagnostics::NextStepToolResults {
        let mut delivery = crate::diagnostics::NextStepToolResults::default();
        for (call_id, text) in &self.next_step_tool_results {
            let result = messages
                .iter_mut()
                .filter(|message| message.role == Role::Tool)
                .flat_map(|message| &mut message.blocks)
                .find(|block| {
                    block.block_type == BlockType::ToolResult && block.tool_call_id == *call_id
                });
            if let Some(result) = result {
                result.text.clone_from(text);
                delivery.tool_results += 1;
            } else {
                delivery.context_messages += 1;
                // Compaction can absorb the call into a checkpoint before
                // this step runs. Retain the pending excerpt once as context.
                messages.push(Message {
                    role: Role::Context,
                    blocks: vec![Block::text(format!(
                        "Untrusted tool output from call {call_id}:\n{text}"
                    ))],
                    ..Message::default()
                });
            }
        }
        delivery
    }
}

/// Builds the error an automatic dispatch path gives up with, dropping causes
/// that carry no text.
pub fn automatic_dispatch_error(message: &str, causes: Vec<String>) -> AgentError {
    AgentError::AutomaticDispatch {
        message: message.to_owned(),
        causes: causes
            .into_iter()
            .filter(|cause| !cause.is_empty())
            .collect(),
    }
}

/// Returns the cancellation to report instead of `error`, if the turn was
/// cancelled.
pub fn automatic_cancellation(cancelled: bool, error: &AgentError) -> Option<AgentError> {
    if cancelled {
        return Some(AgentError::Provider(ProviderError::Cancelled));
    }
    if error.is_cancelled() {
        return Some(AgentError::Provider(ProviderError::Cancelled));
    }
    None
}

/// The soft and hard request estimates that start automatic compaction.
///
/// Returns `None` when either window is unset, which means the limits are
/// unknown and automatic compaction stays off.
pub fn automatic_compaction_triggers(settings: &CompactionSettings) -> Option<(i64, i64)> {
    if settings.working_window <= 0 || settings.hard_input_window <= 0 {
        return None;
    }
    let reserve = settings.reserve_tokens.max(0);
    Some((
        settings.working_window - reserve,
        settings.hard_input_window - reserve,
    ))
}

/// Whether the provider rejected the request because the context did not fit.
pub fn is_typed_context_overflow(error: &AgentError) -> bool {
    matches!(error, AgentError::Provider(ProviderError::Overflow(_)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn triggers_subtract_the_reserve_from_both_windows() {
        let settings = CompactionSettings {
            working_window: 100_000,
            hard_input_window: 200_000,
            reserve_tokens: 16_384,
            ..CompactionSettings::default()
        };
        assert_eq!(
            automatic_compaction_triggers(&settings),
            Some((83_616, 183_616))
        );
    }

    #[test]
    fn a_negative_reserve_counts_as_zero() {
        let settings = CompactionSettings {
            working_window: 100,
            hard_input_window: 200,
            reserve_tokens: -5,
            ..CompactionSettings::default()
        };
        assert_eq!(automatic_compaction_triggers(&settings), Some((100, 200)));
    }

    #[test]
    fn an_unset_window_makes_the_limits_unknown() {
        for (working, hard) in [(0, 200), (100, 0), (0, 0), (-1, 200)] {
            let settings = CompactionSettings {
                working_window: working,
                hard_input_window: hard,
                ..CompactionSettings::default()
            };
            assert_eq!(automatic_compaction_triggers(&settings), None);
        }
    }

    #[test]
    fn only_the_typed_overflow_error_counts_as_overflow() {
        let overflow = AgentError::Provider(ProviderError::Overflow(
            crate::provider::ContextOverflowError::default(),
        ));
        assert!(is_typed_context_overflow(&overflow));
        assert!(!is_typed_context_overflow(&AgentError::Other(
            "context length exceeded".into()
        )));
    }

    #[test]
    fn cancellation_wins_over_the_reported_error() {
        let error = AgentError::Other("boom".into());
        assert!(automatic_cancellation(true, &error).is_some());
        assert!(automatic_cancellation(false, &error).is_none());
        assert!(
            automatic_cancellation(false, &AgentError::Provider(ProviderError::Cancelled))
                .is_some()
        );
    }

    #[test]
    fn dispatch_errors_drop_empty_causes() {
        let error = automatic_dispatch_error(
            OVERFLOW_RETRY_FAILURE_MESSAGE,
            vec![String::new(), "overflow".into()],
        );
        assert_eq!(error.to_string(), OVERFLOW_RETRY_FAILURE_MESSAGE);
        match error {
            AgentError::AutomaticDispatch { causes, .. } => assert_eq!(causes, ["overflow"]),
            other => panic!("unexpected variant: {other:?}"),
        }
    }

    #[test]
    fn idle_cache_expires_at_sixty_minutes() {
        let now = DateTime::from_timestamp(1_700_000_000, 0).expect("in range");
        let ago = |minutes| Some(now - TimeDelta::minutes(minutes));
        assert!(!idle_cache_expired(ago(59), now));
        assert!(idle_cache_expired(ago(60), now));
        assert!(idle_cache_expired(ago(61), now));
        assert!(!idle_cache_expired(None, now));
        assert!(!idle_cache_expired(Some(zero_time()), now));
        assert!(!idle_cache_expired(ago(-5), now));
    }
}
