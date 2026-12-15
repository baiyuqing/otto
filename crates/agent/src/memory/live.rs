//! Ephemeral recall display and assistant self-reporting, not delivery evidence.

use std::collections::BTreeMap;

use otto_core::model::{BlockType, FinishReason, Message, ToolDefinition};
use serde::Deserialize;

/// A sink for one foreground turn, never the runtime event sink.
pub type RecallSink<'a> = &'a mut (dyn FnMut(LiveRecall) + Send);

/// Deliberately has no wire or persistence representation.
#[derive(Clone, PartialEq, Eq)]
pub struct LiveRecall {
    /// The persisted user message this projection belongs to.
    pub message_id: String,
    pub outcome: RecallOutcome,
    pub records: Vec<MemoryUse>,
    pub finished: bool,
}

#[derive(Clone, PartialEq, Eq)]
pub struct MemoryUse {
    pub id: String,
    /// `None` means that the assistant did not report a decision.
    pub used: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
            .field("finished", &self.finished)
            .finish_non_exhaustive()
    }
}

impl LiveRecall {
    pub(crate) fn for_display(&self, redactor: &otto_redact::redactor::Redactor) -> Self {
        let mut view = self.clone();
        for record in &mut view.records {
            record.id = redactor
                .redact_local_recall(&record.id)
                .unwrap_or_else(|| "[hidden]".into());
        }
        view
    }
}

pub(crate) const REPORT_TOOL: &str = "otto_report_memory_use";

pub(crate) fn report_tool() -> ToolDefinition {
    ToolDefinition {
        name: REPORT_TOOL.into(),
        description: concat!(
            "Report which automatically recalled memory IDs influenced this turn's answer or actions. ",
            "For each ID you can assess, report used=true if it influenced your work, false otherwise. ",
            "Omit uncertain IDs. Call alongside your normal answer or other tool calls, not instead of them. ",
            "This report does not change memory."
        ).into(),
        parameters: Some(serde_json::value::to_raw_value(&serde_json::json!({
            "type":"object", "additionalProperties":false, "required":["records"],
            "properties":{"records":{"type":"array","maxItems":64,"items":{
                "type":"object","additionalProperties":false,"required":["id","used"],
                "properties":{"id":{"type":"string"},"used":{"type":"boolean"}}
            }}}
        })).expect("static report schema serializes")),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Report {
    records: Vec<ReportedUse>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReportedUse {
    id: String,
    used: bool,
}

/// Consumes the presentation-only call before the response reaches hooks,
/// transcript, or tool execution. Accepts only IDs verified in this request.
pub(crate) fn take_reports(
    message: &mut Message,
    eligible: &[String],
    reports: &mut BTreeMap<String, bool>,
) -> bool {
    let before = message.blocks.len();
    message.blocks.retain(|block| {
        if block.block_type != BlockType::ToolCall || block.tool_name != REPORT_TOOL {
            return true;
        }
        if let Some(raw) = &block.arguments
            && raw.get().len() <= 32_768
            && let Ok(report) = serde_json::from_str::<Report>(raw.get())
            && report.records.len() <= 64
        {
            for item in report.records {
                if eligible.contains(&item.id) {
                    // A record can influence an earlier step even if later skipped.
                    reports
                        .entry(item.id)
                        .and_modify(|used| *used |= item.used)
                        .or_insert(item.used);
                }
            }
        }
        false
    });
    let stripped = before != message.blocks.len();
    if stripped
        && !message.has_tool_call()
        && message.finish_reason == Some(FinishReason::ToolCalls)
    {
        message.finish_reason = Some(FinishReason::Stop);
    }
    stripped && !message.has_tool_call() && message.text().trim().is_empty()
}

#[cfg(test)]
mod tests;
