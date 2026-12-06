//! Evidence collected alongside ordinary recall, without changing selection or rendering.

use std::collections::HashMap;

use super::context_report::{WorkspaceRecallItem, WorkspaceRecallSnapshot, WorkspaceRecallStatus};
use super::memory::Record;
use crate::model::{BlockType, Message};
use crate::provider::Request;
use crate::session::MemoryRecordRef;

#[derive(Default)]
pub(super) struct TurnRecallEvidence {
    pub(super) query: Option<String>,
    pub(super) status: WorkspaceRecallStatus,
    /// Indexed by the original recall result, not by record ID.
    pub(super) retained: Vec<bool>,
    pub(super) updated_notices: Vec<MemoryRecordRef>,
    pub(super) bodies_redacted: bool,
    pub(super) notices_redacted: bool,
}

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

impl TurnRecallEvidence {
    pub(super) fn snapshot(
        &self,
        recalled: &[Record],
        memory: MemoryMessageEvidence,
        sent_at: i64,
        position: Option<u32>,
    ) -> WorkspaceRecallSnapshot {
        let mut counts = HashMap::new();
        for record in recalled {
            *counts.entry(record.id.as_str()).or_insert(0usize) += 1;
        }
        let records = recalled
            .iter()
            .enumerate()
            .map(|(index, record)| {
                let identified = !record.id.is_empty()
                    && !record.scope.namespace.is_empty()
                    && !record.scope.id.is_empty()
                    && record
                        .revision
                        .as_deref()
                        .is_some_and(|rev| !rev.is_empty())
                    && counts[record.id.as_str()] == 1;
                let (sent, updated_notice) = if identified {
                    self.evidence_for(index, record, memory)
                } else {
                    (None, None)
                };
                WorkspaceRecallItem {
                    id: record.id.clone(),
                    revision: record.revision.clone(),
                    scope: record.scope.clone(),
                    standing: record.standing,
                    sent,
                    updated_notice,
                }
            })
            .collect();
        WorkspaceRecallSnapshot {
            sent_at,
            query: self.query.clone(),
            status: self.status,
            records,
            position,
        }
    }

    fn evidence_for(
        &self,
        index: usize,
        record: &Record,
        memory: MemoryMessageEvidence,
    ) -> (Option<bool>, Option<bool>) {
        let retained = self.retained.get(index).copied();
        match memory {
            MemoryMessageEvidence::Unverified => (None, None),
            MemoryMessageEvidence::Absent => (retained.filter(|retained| !retained), Some(false)),
            MemoryMessageEvidence::Verified(_) => {
                let sent = retained.filter(|retained| !retained || !self.bodies_redacted);
                let updated_notice = (!self.notices_redacted).then(|| {
                    self.updated_notices
                        .iter()
                        .any(|notice| notice.id == record.id && notice.revision == record.revision)
                });
                (sent, updated_notice)
            }
        }
    }
}

#[cfg(test)]
mod tests;
