//! Content-free, operation-correlated ChatGPT request comparison.
use super::*;
use otto_core::diagnostics::{PrefixSink, PromptPrefix};

impl PrefixSink for Span {
    fn observe_prefix(&self, prefix: PromptPrefix) {
        self.log.write(
            json!({"schema_version": 1, "event": "prompt_prefix", "session_id": self.session,
            "task_id": self.task, "operation_id": self.operation, "prefix": prefix}),
        );
    }
}
