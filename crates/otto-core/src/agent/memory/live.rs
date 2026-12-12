//! Ephemeral recall display, not evidence of provider delivery.

/// A sink for one foreground turn, never the runtime event sink.
pub type RecallSink<'a> = &'a mut (dyn FnMut(LiveRecall) + Send);

/// Deliberately has no wire or persistence representation.
#[derive(Clone, PartialEq, Eq)]
pub struct LiveRecall {
    /// The persisted user message this projection belongs to.
    pub message_id: String,
    pub outcome: RecallOutcome,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecallOutcome {
    NotRun,
    Failed,
    /// The binding answered with this many records, possibly none.
    Returned(usize),
}

impl std::fmt::Debug for LiveRecall {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LiveRecall")
            .field("outcome", &self.outcome)
            .finish_non_exhaustive()
    }
}
