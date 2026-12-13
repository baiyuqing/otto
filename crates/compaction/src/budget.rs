//! Token budgets of a compaction: what the retained messages may occupy and
//! what the transcript costs after the checkpoint.

use otto_context_estimate::estimate_request;
use otto_core::model::{Message, Role, ToolDefinition};
use otto_core::provider::{Request, RequestSizer};
use otto_transcript::CompactionMetadata;

use crate::compaction_select::COMPACTION_SUMMARY_DISPLAY_PREFIX;

/// The agent settings the compaction functions read: the request shape of the
/// summary and estimate requests, the request sizer, and the input window.
/// The agent builds it from its `Options`; this crate does not depend on the
/// agent.
#[derive(Clone, Copy, Default)]
pub struct CompactionRequestSettings<'a> {
    pub model: &'a str,
    pub system_prompt: &'a str,
    pub thinking: &'a str,
    /// Sent as `Request::cache_key`; empty means none.
    pub cache_key: &'a str,
    /// Measures the serialized size of a request. A summary request cannot be
    /// built without it.
    pub request_sizer: Option<&'a (dyn RequestSizer + Send + Sync)>,
    /// The provider's hard input ceiling, in tokens. Zero or less is unknown.
    pub hard_input_window: i64,
    /// Headroom subtracted from the hard input window.
    pub reserve_tokens: i64,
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
pub fn compaction_retained_budget(
    settings: &CompactionRequestSettings<'_>,
    tools: &[ToolDefinition],
) -> i64 {
    if settings.hard_input_window <= 0 {
        return 0;
    }
    let input_budget = settings
        .hard_input_window
        .saturating_sub(settings.reserve_tokens.max(0));
    if input_budget <= 0 {
        return 1;
    }
    let fixed_overhead = estimate_compacted_context(settings, tools, "", &[]);
    input_budget.saturating_sub(fixed_overhead).max(1)
}

/// Estimates what the transcript will cost after the checkpoint: the summary
/// as one synthetic context message, then the retained messages.
///
/// The estimate runs against an empty active checkpoint, which forces the
/// content fallback rather than trusting usage recorded on a retained
/// assistant message from the pre-compaction prompt.
pub fn estimate_compacted_context(
    settings: &CompactionRequestSettings<'_>,
    tools: &[ToolDefinition],
    summary: &str,
    retained: &[Message],
) -> i64 {
    let mut messages = Vec::with_capacity(retained.len() + 1);
    messages.push(Message {
        role: Role::Context,
        context_type: "compaction".into(),
        display: true,
        blocks: vec![otto_core::model::Block::text(format!(
            "{COMPACTION_SUMMARY_DISPLAY_PREFIX}{summary}"
        ))],
        ..Message::default()
    });
    messages.extend_from_slice(retained);
    let request = Request {
        model: settings.model.to_owned(),
        system_prompt: settings.system_prompt.to_owned(),
        thinking: settings.thinking.to_owned(),
        messages,
        tools: tools.to_vec(),
        cache_key: settings.cache_key.to_owned(),
        ..Request::default()
    };
    estimate_request(&request, Some(&CompactionMetadata::default()))
}
