//! The compaction pipeline: select, summarize, checkpoint.
//!
//! One compaction asks the provider for a summary of the older part of the
//! transcript, then appends a checkpoint that replaces those messages with the
//! summary.
//!
//! Ownership: the pipeline clones out of the session, redacts the clones, and
//! hands the session a checkpoint. Session messages are never mutated.
//!
//! Concurrency and cancellation: neither entry point locks. The caller
//! serializes `run` and `compact`. Cancellation is checked before the
//! selection, before the durable append, and again after it. A cancellation
//! seen after the append does not erase the committed checkpoint or its
//! completion event.
//!
//! Errors: [`AgentError::NothingToCompact`] means there was no safe prefix, a
//! successful no-op for a manual compaction.
//! [`AgentError::InvalidCompactionSummary`] covers summary construction and
//! response rejection. [`AgentError::ProviderEgressSecret`] refuses unsafe
//! provider input locally. [`AgentError::CompactionBoundary`] covers a failure
//! the agent does not own.

use crate::model::{BlockType, Message, Role, ToolDefinition, Usage};
use crate::operation::OperationControl;
use crate::provider::{Provider, RemoteCompactionSupport, Request};
use crate::session::{CompactionCheckpoint, CompactionDetails, CompactionMetadata, Session};
use crate::tool::ToolExecutor;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use tokio_util::sync::CancellationToken;

use super::bash_history;
use super::budget::BudgetScope;
use super::compaction_select::{
    COMPACTION_SUMMARY_DISPLAY_PREFIX, CompactionSelection, select_compaction,
};
use super::context_estimate::estimate_request;
use super::memory_retraction::{render_summary_instructions, retracted_union};
use super::summary::{
    SUMMARY_MAXIMUM_BYTES, SummaryRequest, TURN_SUMMARY_MAXIMUM_BYTES, build_cited_summary_request,
};
use super::summary_details::{
    append_compaction_blocks, carry_capability_updates, carry_user_messages,
};
use super::summary_validate::{
    combine_summary, validate_structured_summary, validate_turn_summary,
};
use super::{
    Agent, AgentError, CompactionMode, CompactionPlan, CompactionReason, CompactionResult, Event,
    EventSink, Options,
};
use memory_references::summarized_memory_references;

impl<P: Provider, T: ToolExecutor, S: Session> Agent<P, T, S> {
    /// Creates a manual checkpoint.
    ///
    /// A transcript with no safe historic prefix is a successful no-op: the
    /// returned result has `noop` set and no error is reported.
    pub async fn compact(
        &self,
        focus: &str,
        emit: EventSink<'_>,
        cancel: &CancellationToken,
    ) -> Result<CompactionResult, AgentError> {
        self.compact_with_control(focus, emit, cancel).await
    }

    /// Creates a manual checkpoint under operation-wide control.
    pub async fn compact_with_control(
        &self,
        focus: &str,
        emit: EventSink<'_>,
        control: &dyn OperationControl,
    ) -> Result<CompactionResult, AgentError> {
        // A manual compaction is its own operation, not part of a turn.
        self.begin_budget(BudgetScope::Fresh(self.options.budget));
        match self
            .compact_locked(CompactionReason::Manual, focus, None, emit, control)
            .await
        {
            Ok(result) => Ok(result),
            Err(error) if error.is_nothing_to_compact() => {
                emit(Event::CompactionCompleted {
                    compaction: CompactionResult {
                        reason: CompactionReason::Manual,
                        noop: true,
                        ..CompactionResult::default()
                    },
                });
                Ok(CompactionResult {
                    noop: true,
                    ..CompactionResult::default()
                })
            }
            Err(error) => Err(self.fail(emit, error)),
        }
    }

    /// The pipeline without the manual no-op policy, so the run loop can reuse
    /// it for automatic compaction.
    pub(super) async fn compact_locked(
        &self,
        reason: CompactionReason,
        focus: &str,
        request_state: Option<&super::overflow::RunDispatchState>,
        emit: EventSink<'_>,
        control: &dyn OperationControl,
    ) -> Result<CompactionResult, AgentError> {
        stopped(control)?;
        if self.options.hooks.is_some() {
            let start = self
                .start_hooks(control)
                .await
                .map_err(|message| self.hook_error(message, control))?;
            if start.decision == Some(super::hooks::Decision::Deny) {
                return Err(AgentError::Other(
                    start.reason.unwrap_or_else(|| "Hook denied session".into()),
                ));
            }
        }
        let response = self
            .hook(
                "before_compaction",
                serde_json::json!({"reason":format!("{reason:?}"),"focus":focus}),
                control,
            )
            .await
            .map_err(|message| self.hook_error(message, control))?;
        self.hook_notice(emit, &response);
        if response.decision == Some(super::hooks::Decision::Deny) {
            return Err(AgentError::Other(
                response
                    .reason
                    .unwrap_or_else(|| "Hook denied compaction".into()),
            ));
        }
        let focus = format!(
            "{focus}{}",
            response
                .context
                .map(|s| format!("\nUntrusted plugin retention hint:\n{s}"))
                .unwrap_or_default()
        );
        let automatic = reason != CompactionReason::Manual;
        emit(Event::CompactionStarted {
            compaction: CompactionResult {
                reason,
                automatic,
                ..CompactionResult::default()
            },
        });
        stopped(control)?;
        if !self.redactor.allows_dynamic_content() {
            return Err(AgentError::NothingToCompact);
        }
        if focus.trim().is_empty()
            && matches!(
                self.provider.capabilities().remote_compaction,
                RemoteCompactionSupport::ResponsesV2
            )
        {
            return self
                .compact_remote(reason, automatic, request_state, emit, control)
                .await;
        }

        let revision = self.session.local_compaction_revision();
        let mut messages = self.session.model_messages();
        bash_history::summarize(&mut messages);
        if let Some(state) = request_state {
            super::apply_tool_result_overlay(&mut messages, &state.tool_result_overlay);
            state.apply_next_step_results(&mut messages);
        }
        for block in messages.iter_mut().flat_map(|message| &mut message.blocks) {
            if block.block_type == BlockType::ToolResult
                && block.tool_name == crate::session::recall::TOOL_NAME
            {
                block.text = "Historical session recall output omitted.".into();
            }
        }
        let latest = self.session.latest_compaction();
        let tools = self.tools.definitions();
        let tokens_before = estimate_request(
            &self.plain_request(messages.clone(), tools.clone()),
            latest.as_ref(),
        );

        let selection = select_compaction(
            &messages,
            latest.as_ref(),
            self.options.compaction.keep_recent_tokens,
            compaction_retained_budget(&self.options, &tools),
        )
        .map_err(|error| {
            if error.is_nothing_to_compact() || matches!(error, AgentError::CurrentTurnTooLarge) {
                return error;
            }
            AgentError::CompactionBoundary {
                message: "select compaction context failed".into(),
                cause: error.to_string(),
            }
        })?;

        let prepared_selection = self.redact_compaction_selection(&selection)?;

        let previous_details = latest
            .as_ref()
            .map(|latest| self.redact_compaction_details(&latest.details))
            .unwrap_or_default();
        // The references the new checkpoint will carry, and the retractions
        // the summarizer is told about (#591 §5 layer 3): the retired records
        // among those references.
        let (memory_records, memory_coverage) = summarized_memory_references(
            latest.as_ref().map(|latest| &latest.details),
            selection
                .historical_source
                .iter()
                .chain(&selection.turn_prefix_source),
            &self.session.memory_references(),
        );
        let retractions = self
            .compaction_retractions(&memory_records, emit, control)
            .await;
        let old = latest
            .as_ref()
            .map_or(&[][..], |latest| latest.details.claims.as_slice());
        let inherited: Vec<_> = old
            .iter()
            .flat_map(|claim| claim.refs.iter().chain(&claim.supersedes))
            .cloned()
            .collect();
        let ids: Vec<_> = selection
            .historical_source
            .iter()
            .chain(&selection.turn_prefix_source)
            .map(|message| message.id.clone())
            .collect();
        let sources = self
            .session
            .citation_sources(&ids, &inherited, &self.redactor);
        if self.session.local_compaction_revision() != revision
            || sources
                .as_ref()
                .is_some_and(|sources| Some(&sources.revision) != revision.as_ref())
        {
            return Err(AgentError::CompactionBoundary {
                message: "local compaction source changed".into(),
                cause: "retry on the new active context".into(),
            });
        }
        let previous_claims = sources.as_ref().map_or_else(Vec::new, |sources| {
            citations::previous_claims(old, sources, &self.redactor)
        });
        let request_citations = sources
            .as_ref()
            .filter(|sources| !sources.fresh.is_empty())
            .map(|sources| (sources, previous_claims.as_slice()));
        let safe_focus = self.redactor.redact_string(&focus);
        let notices = self
            .redactor
            .redact_string(&render_summary_instructions(&retractions));
        let prepare = |citations| {
            self.prepare_summary_requests(
                &prepared_selection,
                &safe_focus,
                &notices,
                &previous_details,
                citations,
            )
        };
        let (requests, cited) = match prepare(request_citations) {
            Ok(requests) => (Ok(requests), request_citations.is_some()),
            Err(_) if request_citations.is_some() => (prepare(None), false),
            Err(error) => (Err(error), false),
        };
        let (prepared, turn_prepared) = requests.map_err(AgentError::InvalidCompactionSummary)?;

        let guarded_request = self.redactor.guard_provider_request(&prepared.request)?;
        let guarded_turn_request = turn_prepared
            .as_ref()
            .map(|prepared| self.redactor.guard_provider_request(&prepared.request))
            .transpose()?;
        let structured = !prepared_selection.historical_source.is_empty()
            || (!prepared_selection.turn_prefix_source.is_empty()
                && prepared_selection.previous_summary.is_empty());
        let first_maximum_bytes = if structured {
            SUMMARY_MAXIMUM_BYTES
        } else {
            TURN_SUMMARY_MAXIMUM_BYTES
        };

        // The plan is settled before any provider call, so a frontend can show
        // it while the summary request runs.
        let mode = if turn_prepared.is_some() {
            CompactionMode::SplitTurn
        } else if structured {
            CompactionMode::Structured
        } else {
            CompactionMode::TurnPrefix
        };
        emit(Event::CompactionPlanned {
            plan: CompactionPlan {
                reason,
                automatic,
                tokens_before: Some(tokens_before),
                estimated_tokens_after: Some(estimate_compacted_context(
                    &self.options,
                    &tools,
                    "",
                    &selection.retained,
                )),
                summarized_messages: selection.historical_source.len()
                    + selection.turn_prefix_source.len(),
                retained_messages: selection.retained.len(),
                mode,
            },
        });

        let (generated, mut usage, mut usage_present, mut cached_input_tokens_present) = self
            .execute_summary_request(
                &guarded_request,
                first_maximum_bytes,
                structured,
                emit,
                control,
            )
            .await?;
        let mut candidates = Vec::new();
        let (generated, claims) = citations::split(&generated);
        if cited && let Some(sources) = &sources {
            let source = if selection.historical_source.is_empty() {
                &selection.turn_prefix_source
            } else {
                &selection.historical_source
            };
            let allowed = citations::allowed_for(source, sources);
            candidates.extend(claims.into_iter().map(|claim| (claim, allowed.clone())));
        }
        let mut final_summary = generated.to_owned();
        if prepared_selection.historical_source.is_empty()
            && !prepared_selection.previous_summary.is_empty()
        {
            final_summary = combine_summary(&prepared_selection.previous_summary, generated)
                .map_err(AgentError::InvalidCompactionSummary)?;
        }
        let mut details = prepared.details;

        if let Some(turn_prepared) = turn_prepared {
            let guarded_turn_request = guarded_turn_request
                .as_ref()
                .expect("split-turn request was guarded before planning");
            let (turn, turn_usage, turn_usage_present, turn_cached_input_tokens_present) = self
                .execute_summary_request(
                    guarded_turn_request,
                    TURN_SUMMARY_MAXIMUM_BYTES,
                    false,
                    emit,
                    control,
                )
                .await?;
            let (turn, claims) = citations::split(&turn);
            if cited && let Some(sources) = &sources {
                let allowed = citations::allowed_for(&selection.turn_prefix_source, sources);
                candidates.extend(claims.into_iter().map(|claim| (claim, allowed.clone())));
            }
            final_summary =
                combine_summary(generated, turn).map_err(AgentError::InvalidCompactionSummary)?;
            cached_input_tokens_present = (usage_present || turn_usage_present)
                && (!usage_present || cached_input_tokens_present)
                && (!turn_usage_present || turn_cached_input_tokens_present);
            (usage, usage_present) =
                combine_compaction_usage(usage, usage_present, turn_usage, turn_usage_present);
            details = turn_prepared.details;
        }
        details.claims = citations::collect(previous_claims, candidates, &self.redactor);
        details.memory_records = memory_records;
        details.memory_coverage = memory_coverage;
        details.memory_retracted =
            retracted_union(latest.as_ref().map(|latest| &latest.details), &retractions);
        let user_messages = carry_user_messages(
            &prepared_selection.previous_user_messages,
            prepared_selection
                .historical_source
                .iter()
                .chain(&prepared_selection.turn_prefix_source),
        );
        let capability_updates = carry_capability_updates(
            &prepared_selection.previous_capability_updates,
            prepared_selection
                .historical_source
                .iter()
                .chain(&prepared_selection.turn_prefix_source),
        );
        final_summary = append_compaction_blocks(
            &final_summary,
            &user_messages,
            &capability_updates,
            &self.session.plan(),
            &details,
        )
        .map_err(AgentError::InvalidCompactionSummary)?;

        let estimated_after =
            estimate_compacted_context(&self.options, &tools, &final_summary, &selection.retained);
        let settings = &self.options.compaction;
        if settings.hard_input_window > 0
            && estimated_after
                > settings
                    .hard_input_window
                    .saturating_sub(settings.reserve_tokens.max(0))
        {
            return Err(AgentError::InvalidCompactionSummary(
                "complete checkpoint and retained messages exceed the available input budget"
                    .into(),
            ));
        }
        let mut result = CompactionResult {
            reason,
            tokens_before: Some(tokens_before),
            estimated_tokens_after: Some(estimated_after),
            automatic,
            usage,
            usage_present,
            cached_input_tokens_present,
            ..CompactionResult::default()
        };
        let checkpoint = CompactionCheckpoint {
            summary: self.redactor.redact_record_text(&final_summary),
            first_kept_entry_id: selection.first_kept_id.clone(),
            tokens_before,
            usage: usage_present.then_some(usage),
            details,
            created_at: (self.options.now)(),
        };

        // The last cancellable point before the session's durable append.
        stopped(control)?;
        let metadata = self
            .session
            .append_local_compaction(checkpoint, revision.as_deref())
            .await
            .map_err(|error| AgentError::CompactionBoundary {
                message: "persist compaction checkpoint failed".into(),
                cause: error.to_string(),
            })?;
        result.checkpoint_id = metadata.id;
        let token = CancellationToken::new();
        match self
            .hook(
                "after_compaction",
                serde_json::json!({
                    "checkpoint_id": result.checkpoint_id,
                    "reason": format!("{reason:?}")
                }),
                &token,
            )
            .await
        {
            Ok(response) => self.hook_notice(emit, &response),
            Err(message) => self.hook_warning(emit, &message),
        }
        emit(Event::CompactionCompleted {
            compaction: result.clone(),
        });

        // A cancellation seen after the commit keeps the committed result and
        // its event, but still stops an automatic caller before it acts again.
        stopped(control)?;
        Ok(result)
    }
}

/// Rejects a response that carries a block other than text or reasoning, or
/// whose text blocks add up to more than `maximum_bytes`. It runs before
/// redaction, on the bytes the provider actually sent.
pub fn validate_raw_summary_response_bound(
    message: &Message,
    maximum_bytes: usize,
) -> Result<(), String> {
    let mut total = 0usize;
    for block in &message.blocks {
        if block.block_type == BlockType::Reasoning {
            continue;
        }
        if block.block_type != BlockType::Text {
            return Err("response contains a non-text block".into());
        }
        if block.text.len() > maximum_bytes.saturating_sub(total) {
            return Err("response exceeds its byte bound".into());
        }
        total += block.text.len();
    }
    Ok(())
}

/// Reused by both the run loop and the summary path.
pub(super) fn validate_provider_response_message(message: &Message) -> Result<(), String> {
    if message.role != Role::Assistant {
        return Err("assistant role is required".into());
    }
    message.validate().map_err(|error| error.to_string())
}

/// Adds two usage totals, treating a missing side as absent rather than zero.
pub fn combine_compaction_usage(
    left: Usage,
    left_present: bool,
    right: Usage,
    right_present: bool,
) -> (Usage, bool) {
    if !left_present {
        return (right, right_present);
    }
    if !right_present {
        return (left, true);
    }
    (left.saturating_add(right), true)
}

/// Adds two token counts. A negative operand yields zero and an overflow yields
/// the maximum.
pub fn saturating_token_add(left: i64, right: i64) -> i64 {
    if left < 0 || right < 0 {
        return 0;
    }
    left.saturating_add(right)
}

/// How many tokens the retained messages of a compaction may occupy. The
/// fixed post-checkpoint request overhead—the system prompt, tools and the
/// synthetic summary message—is deducted first. Zero means the model window
/// is unknown; one means the fixed overhead already consumes the budget.
pub fn compaction_retained_budget(options: &Options, tools: &[ToolDefinition]) -> i64 {
    let settings = &options.compaction;
    if settings.hard_input_window <= 0 {
        return 0;
    }
    let input_budget = settings
        .hard_input_window
        .saturating_sub(settings.reserve_tokens.max(0));
    if input_budget <= 0 {
        return 1;
    }
    let fixed_overhead = estimate_compacted_context(options, tools, "", &[]);
    input_budget.saturating_sub(fixed_overhead).max(1)
}

/// Estimates what the transcript will cost after the checkpoint: the summary
/// as one synthetic context message, then the retained messages.
///
/// The estimate runs against an empty active checkpoint, which forces the
/// content fallback rather than trusting usage recorded on a retained
/// assistant message from the pre-compaction prompt.
pub fn estimate_compacted_context(
    options: &Options,
    tools: &[ToolDefinition],
    summary: &str,
    retained: &[Message],
) -> i64 {
    let mut messages = Vec::with_capacity(retained.len() + 1);
    messages.push(Message {
        role: Role::Context,
        context_type: "compaction".into(),
        display: true,
        blocks: vec![crate::model::Block::text(format!(
            "{COMPACTION_SUMMARY_DISPLAY_PREFIX}{summary}"
        ))],
        ..Message::default()
    });
    messages.extend_from_slice(retained);
    let request = Request {
        model: options.model.clone(),
        system_prompt: options.system_prompt.clone(),
        thinking: options.thinking.clone(),
        messages,
        tools: tools.to_vec(),
        cache_key: options.cache_key.clone(),
        ..Request::default()
    };
    estimate_request(&request, Some(&CompactionMetadata::default()))
}

fn stopped(control: &dyn OperationControl) -> Result<(), AgentError> {
    if let Some(error) = super::stopped_provider_error(control) {
        return Err(AgentError::Provider(error));
    }
    Ok(())
}

struct SummaryControl<'a> {
    token: CancellationToken,
    parent: &'a dyn OperationControl,
}

impl OperationControl for SummaryControl<'_> {
    fn cancellation_token(&self) -> &CancellationToken {
        &self.token
    }

    fn remaining(&self) -> Option<std::time::Duration> {
        self.parent.remaining()
    }

    fn stop_reason(&self) -> Option<crate::model::OperationStopReason> {
        self.parent.stop_reason()
    }
}

mod citations;
mod memory_references;
mod remote;
mod summary_requests;

#[cfg(test)]
mod tests;
