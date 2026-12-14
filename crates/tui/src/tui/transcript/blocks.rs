//! Which entries produce rows, and where a blank separator row goes.
//!
//! One projection shared by the pure renderer ([`super::lines`]) and the
//! viewport cache ([`super::render_cache::RenderCache`]), so both count the
//! same rows.

use super::{Entry, EntryKind};

/// One visible entry and whether a blank row precedes it.
pub(super) struct Block {
    pub index: usize,
    pub separator: bool,
}

/// Every visible entry is its own block; a blank row separates each block
/// from the one before it, in the compact and the detailed view alike.
/// Entries that render no rows (empty text) produce no block and no separator.
pub(super) fn blocks(entries: &[Entry]) -> Vec<Block> {
    let mut blocks: Vec<Block> = Vec::new();
    for (index, entry) in entries.iter().enumerate() {
        if entry
            .approval
            .as_ref()
            .is_some_and(super::super::approval_display::hidden)
        {
            continue;
        }
        // Mirror empty projections without parsing markdown twice.
        let visible = entry.recall.is_some()
            || entry.approval.is_some()
            || matches!(entry.kind, Some(EntryKind::Tool | EntryKind::LocalCommand))
            || !entry.raw.is_empty();
        if visible {
            blocks.push(Block {
                index,
                separator: !blocks.is_empty(),
            });
        }
    }
    blocks
}
