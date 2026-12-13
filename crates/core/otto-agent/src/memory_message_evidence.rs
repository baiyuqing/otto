//! Proof that the request-local memory message reached the provider request
//! unchanged, so the context report can show it in its own section.

use otto_core::model::{BlockType, Message};
use otto_core::provider::Request;

#[derive(Clone, Copy)]
pub(super) enum MemoryMessageEvidence {
    Absent,
    Verified(usize),
    Unverified,
}

impl MemoryMessageEvidence {
    pub(super) fn verify(
        memory_index: Option<usize>,
        original: Option<&Message>,
        hooked: &Request,
        guarded: &Request,
    ) -> Self {
        let Some(index) = memory_index else {
            return Self::Absent;
        };
        let Some(original) = original else {
            return Self::Unverified;
        };
        // The hook and guard preserve message order. Only the slot the
        // builder inserted can prove origin. Equal text elsewhere can only
        // disqualify the proof, never establish a replacement origin.
        if hooked.messages.get(index) != Some(original)
            || guarded.messages.get(index) != Some(original)
        {
            return Self::Unverified;
        }
        let [block] = original.blocks.as_slice() else {
            return Self::Unverified;
        };
        if block.block_type != BlockType::Text
            || block.text.is_empty()
            || guarded
                .messages
                .iter()
                .enumerate()
                .any(|(other, message)| other != index && has_text(message, &block.text))
        {
            return Self::Unverified;
        }
        Self::Verified(index)
    }

    pub(super) fn index(self) -> Option<usize> {
        match self {
            Self::Verified(index) => Some(index),
            _ => None,
        }
    }
}

/// Exact equality of the concatenated text blocks, without copying history.
fn has_text(message: &Message, expected: &str) -> bool {
    message
        .blocks
        .iter()
        .filter(|block| block.block_type == BlockType::Text)
        .flat_map(|block| block.text.bytes())
        .eq(expected.bytes())
}

#[cfg(test)]
mod tests;
