//! Keeps the last ordinary provider handoff for the context and memory views.

use super::context_report::{SectionKind, SentRequest, WorkspaceRecallSnapshot, sent_sections};
use super::workspace_recall::{MemoryMessageEvidence, TurnRecallEvidence};
use super::{Agent, Arc, RunDispatchState};
use crate::provider::{Provider, Request};
use crate::session::Session;
use crate::tool::ToolExecutor;

pub(super) struct SentOrdinaryRequest {
    pub(super) context: Arc<SentRequest>,
    recall: Arc<WorkspaceRecallSnapshot>,
}

impl<P: Provider, T: ToolExecutor, S: Session> Agent<P, T, S> {
    /// Recall evidence from the last ordinary provider handoff, after hooks
    /// and the redaction guard. `None` before any handoff. It is session-local
    /// and not restored from history or exposed in the context report.
    pub fn workspace_recall_snapshot(&self) -> Option<Arc<WorkspaceRecallSnapshot>> {
        self.last_sent_request
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
            .map(|entry| Arc::clone(&entry.recall))
    }

    /// Publish both views of the same guarded request with one slot update.
    pub(super) fn record_sent_request(
        &self,
        guarded: &Request,
        state: &RunDispatchState,
        recall: &TurnRecallEvidence,
        memory: MemoryMessageEvidence,
        sent_at: i64,
    ) {
        let sections = sent_sections(guarded, &self.options.system_prompt_parts, memory.index());
        let position = sections
            .iter()
            .find(|section| section.kind == SectionKind::Memory)
            .and_then(|section| section.items.first())
            .and_then(|item| item.position);
        let entry = SentOrdinaryRequest {
            context: Arc::new(SentRequest { sent_at, sections }),
            recall: Arc::new(recall.snapshot(&state.recalled, memory, sent_at, position)),
        };
        *self
            .last_sent_request
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(entry);
    }
}
