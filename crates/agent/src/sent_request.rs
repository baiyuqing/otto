//! Keeps the last ordinary provider handoff for the context view.

use super::context_report::{SentRequest, sent_sections};
use super::memory_message_evidence::MemoryMessageEvidence;
use super::{Agent, Arc};
use otto_core::provider::{Provider, Request};
use otto_core::session::Session;
use otto_core::tool::ToolExecutor;

impl<P: Provider, T: ToolExecutor, S: Session> Agent<P, T, S> {
    /// Publish the guarded request as the last sent request.
    pub(super) fn record_sent_request(
        &self,
        guarded: &Request,
        memory: MemoryMessageEvidence,
        sent_at: i64,
    ) {
        let sections = sent_sections(guarded, &self.options.system_prompt_parts, memory.index());
        *self
            .last_sent_request
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) =
            Some(Arc::new(SentRequest { sent_at, sections }));
    }
}
