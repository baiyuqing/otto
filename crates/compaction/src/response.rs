//! Bounds on a provider response that carries a compaction summary.

use otto_core::model::{BlockType, Message, Role};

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
pub fn validate_provider_response_message(message: &Message) -> Result<(), String> {
    if message.role != Role::Assistant {
        return Err("assistant role is required".into());
    }
    message.validate().map_err(|error| error.to_string())
}
