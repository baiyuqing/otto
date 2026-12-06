//! The per-step memory refresh: before every provider step the agent asks the
//! binding for the lifecycle status of the records the conversation refers
//! to, drops recalled records that are no longer active (no re-retrieval),
//! and renders retraction notices for records that left the active state.

use super::memory::{MemoryOutcome, MemoryStage};
use std::collections::BTreeSet;

use super::budget::BudgetScope;
use super::context_report::WorkspaceRecallStatus;
use super::memory::live::{LiveRecall, RecallOutcome, RecallRow, RecallSink, RecallText};
use super::memory::{RecallRequest, Record, RecordLifecycle, RecordStatus, render_memory_context};
use super::memory_retraction::{
    RetractionReason, SummaryNotice, memory_request_text, render_retraction_block,
    select_retraction_notices, select_summary_notices,
};
use super::overflow::RunDispatchState;
use super::workspace_recall::TurnRecallEvidence;
use super::{Agent, AgentError, Event, EventSink};
use crate::model::{Block, Role};
use crate::operation::OperationControl;
use crate::provider::Provider;
use crate::session::{MemoryRecordRef, Session};
use crate::tool::ToolExecutor;

fn status_of<'a>(lifecycle: &'a [RecordLifecycle], id: &str) -> Option<&'a RecordStatus> {
    lifecycle
        .iter()
        .find(|entry| entry.id == id)
        .map(|entry| &entry.status)
}

/// The warning for an affected compaction summary: which checkpoint, which
/// records or the unknown coverage, and the recovery paths. Ids only.
fn summary_warning(notices: &[SummaryNotice]) -> String {
    let checkpoint = notices
        .first()
        .map(|notice| notice.checkpoint_id.as_str())
        .unwrap_or_default();
    let records: Vec<&str> = notices
        .iter()
        .filter_map(|notice| notice.record.as_ref().map(|(id, _)| id.as_str()))
        .collect();
    let cause = if records.is_empty() {
        "has unknown memory coverage, so statements derived from retired records cannot be traced"
            .to_owned()
    } else {
        format!(
            "was written from turns that used memory records now retired ({})",
            records.join(", ")
        )
    };
    format!(
        "compaction summary {checkpoint} {cause}; /compact rebuilds it with the retractions \
         applied, or start a new session"
    )
}

impl<P: Provider, T: ToolExecutor, S: Session> Agent<P, T, S> {
    /// Runs a foreground turn with an optional local-only recall observer.
    #[allow(clippy::too_many_arguments)]
    pub async fn run_with_local_recall(
        &self,
        scope: BudgetScope,
        user_text: &str,
        images: Vec<Block>,
        system_context: &str,
        emit: EventSink<'_>,
        control: &dyn OperationControl,
        local_recall: Option<RecallSink<'_>>,
    ) -> Result<(), AgentError> {
        self.run_with_image_system_context_control_kind(
            scope,
            user_text,
            images,
            system_context,
            emit,
            control,
            false,
            local_recall,
        )
        .await
    }

    pub(super) fn memory_sample(
        &self,
        stage: super::memory::MemoryStage,
        outcome: super::memory::MemoryOutcome,
        start: Option<std::time::Duration>,
    ) {
        if let Some(telemetry) = &self.options.memory_telemetry {
            (telemetry.observe)(
                stage,
                outcome,
                start.map(|start| telemetry.clock.elapsed().saturating_sub(start)),
            );
        }
    }

    fn memory_started(&self) -> Option<std::time::Duration> {
        self.options
            .memory_telemetry
            .as_ref()
            .map(|t| t.clock.elapsed())
    }

    pub(super) async fn recall_for_turn(
        &self,
        redacted: String,
        state: &mut RunDispatchState,
        emit: EventSink<'_>,
        control: &dyn OperationControl,
    ) -> TurnRecallEvidence {
        let Some(binding) = &self.options.memory else {
            self.memory_sample(MemoryStage::Recall, MemoryOutcome::Skipped, None);
            return TurnRecallEvidence::default();
        };
        let request = RecallRequest {
            query: redacted,
            limit: self.options.memory_recall_limit,
            token_budget: self.options.memory_recall_token_budget,
        };
        let started = self.memory_started();
        let result = binding.recall(&request, control.cancellation_token()).await;
        self.memory_sample(
            MemoryStage::Recall,
            result
                .as_ref()
                .map_or_else(|e| e.kind.into(), |_| MemoryOutcome::Success),
            started,
        );
        match result {
            Ok(result) => {
                let started = self.memory_started();
                let rendered = render_memory_context(&result.records, result.project.as_ref());
                state.memory_context = self.redactor.redact_string(&rendered);
                self.memory_sample(MemoryStage::Render, MemoryOutcome::Success, started);
                state.memory_project = result.project;
                state.memory_record_ids = result
                    .records
                    .iter()
                    .map(|record| record.id.clone())
                    .collect();
                state.memory_records = result
                    .records
                    .iter()
                    .map(|record| MemoryRecordRef {
                        id: record.id.clone(),
                        revision: record.revision.clone(),
                    })
                    .collect();
                let recall = TurnRecallEvidence {
                    query: Some(request.query),
                    status: WorkspaceRecallStatus::Returned,
                    retained: vec![true; result.records.len()],
                    bodies_redacted: state.memory_context != rendered,
                    ..TurnRecallEvidence::default()
                };
                state.recalled = result.records;
                recall
            }
            Err(_) => {
                // Error details can contain a private query or backend payload.
                emit(Event::MemoryWarning {
                    message: "Automatic memory recall failed".into(),
                });
                TurnRecallEvidence {
                    query: Some(request.query),
                    status: WorkspaceRecallStatus::Failed,
                    ..TurnRecallEvidence::default()
                }
            }
        }
    }

    pub(super) fn publish_local_recall(
        &self,
        sink: RecallSink<'_>,
        message_id: String,
        status: WorkspaceRecallStatus,
        records: &[Record],
    ) {
        let outcome = match status {
            WorkspaceRecallStatus::NotRun => RecallOutcome::NotRun,
            WorkspaceRecallStatus::Failed => RecallOutcome::Failed,
            WorkspaceRecallStatus::Returned => {
                let show_text = self
                    .options
                    .memory
                    .as_ref()
                    .is_some_and(|b| b.allows_local_recall_text());
                RecallOutcome::Returned(
                    records
                        .iter()
                        .map(|record| RecallRow {
                            standing: record.standing,
                            text: if show_text {
                                RecallText::from_record(record, &self.redactor)
                            } else {
                                None
                            },
                        })
                        .collect(),
                )
            }
        };
        sink(LiveRecall {
            message_id,
            outcome,
        });
    }

    /// Refreshes `state.memory_context` and `state.retraction_context` for the
    /// next provider step. A lifecycle failure is a memory warning and keeps
    /// the previous request content.
    pub(super) async fn refresh_memory_context(
        &self,
        emit: EventSink<'_>,
        state: &mut RunDispatchState,
        recall: &mut TurnRecallEvidence,
        control: &dyn OperationControl,
    ) {
        let Some(binding) = &self.options.memory else {
            return;
        };
        let referenced = self.referenced_memory_records(state);
        let mut ids: BTreeSet<String> = referenced
            .iter()
            .map(|reference| reference.id.clone())
            .collect();
        ids.extend(state.recalled.iter().map(|record| record.id.clone()));
        // Unreferenced recall content has no lifecycle identity to inspect.
        let ids: Vec<String> = ids.into_iter().filter(|id| !id.is_empty()).collect();
        if ids.is_empty() {
            return;
        }
        let started = self.memory_started();
        let result = binding.lifecycle(&ids, control.cancellation_token()).await;
        self.memory_sample(
            MemoryStage::Lifecycle,
            result
                .as_ref()
                .map_or_else(|e| e.kind.into(), |_| MemoryOutcome::Success),
            started,
        );
        let lifecycle = match result {
            Ok(lifecycle) => lifecycle,
            Err(error) => {
                emit(Event::MemoryWarning {
                    message: error.to_string(),
                });
                return;
            }
        };
        recall.retained.clear();
        let mut active = Vec::new();
        for record in &state.recalled {
            let retained = status_of(&lifecycle, &record.id).is_none_or(|status| {
                matches!(status, RecordStatus::Active | RecordStatus::Unknown)
            });
            recall.retained.push(retained);
            if retained {
                active.push(record.clone());
            }
        }
        let rendered = render_memory_context(&active, state.memory_project.as_ref());
        state.memory_context = self.redactor.redact_string(&rendered);
        recall.bodies_redacted = state.memory_context != rendered;
        state.memory_record_ids = active.iter().map(|record| record.id.clone()).collect();
        let notices = select_retraction_notices(&referenced, &lifecycle);
        let latest = self.session.latest_compaction();
        let summary_notices = select_summary_notices(
            latest.as_ref(),
            self.session.remote_compaction().is_some(),
            &lifecycle,
            &notices,
        );
        if !summary_notices.is_empty() && !state.summary_warning_sent {
            state.summary_warning_sent = true;
            emit(Event::MemoryWarning {
                message: summary_warning(&summary_notices),
            });
        }
        let rendered = render_retraction_block(&notices, &summary_notices);
        state.retraction_context = self.redactor.redact_string(&rendered);
        recall.notices_redacted = state.retraction_context != rendered;
        recall.updated_notices = notices
            .into_iter()
            .filter(|notice| notice.reason == RetractionReason::Updated)
            .map(|notice| MemoryRecordRef {
                id: notice.id,
                revision: notice.revision,
            })
            .collect();
        *self
            .last_memory_context
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) =
            memory_request_text(&state.memory_context, &state.retraction_context);
    }

    /// The record references still in the model view: the persisted
    /// references of earlier user turns whose message is in the model
    /// messages, the latest checkpoint's references, and the records this
    /// turn already sent in an earlier step.
    fn referenced_memory_records(&self, state: &RunDispatchState) -> Vec<MemoryRecordRef> {
        let model_messages = self.session.model_messages();
        let current_turn = model_messages
            .iter()
            .rev()
            .find(|message| message.role == Role::User)
            .map(|message| message.id.clone());
        let visible: BTreeSet<&str> = model_messages
            .iter()
            .filter(|message| message.role == Role::User)
            .map(|message| message.id.as_str())
            .collect();
        let mut referenced: Vec<MemoryRecordRef> = Vec::new();
        for turn in self.session.memory_references() {
            if Some(&turn.user_message_id) == current_turn.as_ref()
                || !visible.contains(turn.user_message_id.as_str())
            {
                continue;
            }
            referenced.extend(turn.records);
        }
        if let Some(latest) = self.session.latest_compaction() {
            referenced.extend(latest.details.memory_records);
        }
        referenced.extend(
            state
                .recalled
                .iter()
                .filter(|record| state.sent_record_ids.contains(&record.id))
                .map(|record| MemoryRecordRef {
                    id: record.id.clone(),
                    revision: record.revision.clone(),
                }),
        );
        referenced
    }
}
