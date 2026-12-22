//! Content-free, operation-correlated provider request diagnostics.
use super::*;
use otto_core::diagnostics::{HttpFailure, PrefixSink, PromptPrefix, ToolResultUsage};

impl PrefixSink for Span {
    fn observe_prefix(&self, prefix: PromptPrefix) {
        self.log.write(
            json!({"schema_version": 1, "event": "prompt_prefix", "session_id": self.session,
            "task_id": self.task, "operation_id": self.operation, "prefix": prefix}),
        );
    }
}

impl Observer for Span {
    fn prefix_sink(&self) -> Option<&dyn otto_core::diagnostics::PrefixSink> {
        Some(self)
    }
    fn http_failure(&self, failure: HttpFailure) {
        let p = self
            .progress
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if p.finished {
            return;
        }
        self.log.write(json!({
            "schema_version": 1,
            "event": "provider_http_failure",
            "session_id": self.session,
            "task_id": self.task,
            "operation_id": self.operation,
            "span_id": self.id,
            "kind": self.kind,
            "provider": self.provider,
            "model": self.model,
            "attempt": p.attempt,
            "http_failure": failure,
        }));
    }
    fn tool_result_usage(&self, usage: &[ToolResultUsage]) {
        self.log.write(json!({
            "schema_version": 1,
            "event": "tool_result_usage",
            "session_id": self.session,
            "task_id": self.task,
            "operation_id": self.operation,
            "span_id": self.id,
            "tools": usage,
        }));
    }
    fn activity(&self, phase: Phase, bytes: usize, status: Option<u16>) {
        let mut p = self
            .progress
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if p.finished {
            return;
        }
        p.phase = phase;
        p.last_activity_ms = self.elapsed();
        let immediate = match phase {
            Phase::Sending => {
                p.attempt = p
                    .next_attempt
                    .take()
                    .unwrap_or_else(|| p.attempt.saturating_add(1));
                p.http_status = None;
                p.retry_delay_ms = None;
                true
            }
            Phase::Headers => {
                p.http_status = status;
                true
            }
            Phase::Receiving => {
                let first = p.last_network_ms.is_none();
                p.last_network_ms = Some(p.last_activity_ms);
                if first {
                    p.first_network_ms = Some(p.last_activity_ms);
                }
                p.network_bytes = p.network_bytes.saturating_add(bytes as u64);
                first
            }
            Phase::StreamingText | Phase::StreamingReasoning | Phase::StreamingTool => {
                let first = p.last_model_ms.is_none();
                p.last_model_ms = Some(p.last_activity_ms);
                if first {
                    p.first_model_ms = Some(p.last_activity_ms);
                }
                p.model_bytes = p.model_bytes.saturating_add(bytes as u64);
                p.stream_events = p.stream_events.saturating_add(1);
                first
            }
            _ => false,
        };
        if immediate {
            self.record("activity", &p, None);
        }
    }
    fn retry(&self, attempt: u32, delay_ms: u64, reason: RetryReason) {
        let mut p = self
            .progress
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if p.finished {
            return;
        }
        p.phase = Phase::RetryWait;
        p.last_activity_ms = self.elapsed();
        p.next_attempt = Some(attempt);
        p.retry_delay_ms = Some(delay_ms);
        p.last_retry_reason = Some(reason);
        self.record("provider_retry", &p, None);
    }
    fn finish(&self, finish: Finish) {
        let mut p = self
            .progress
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if p.finished {
            return;
        }
        p.finished = true;
        self.record("operation_finished", &p, Some(&finish));
        self.log
            .active
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&self.id);
    }
    fn abandoned(&self) {
        let mut p = self
            .progress
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if p.finished {
            return;
        }
        p.finished = true;
        self.record("operation_abandoned", &p, None);
        self.log
            .active
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&self.id);
    }
}
