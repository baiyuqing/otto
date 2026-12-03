//! View-only grouping: original entries and session history stay untouched.

use std::ops::Range;

use otto_core::model::{EffectCertainty, OperationDisposition};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthChar;

use super::{Entry, EntryKind};

pub(super) struct Block {
    pub range: Range<usize>,
    pub separator: bool,
    pub summary: Option<Line<'static>>,
}

fn successful(entry: &Entry) -> bool {
    entry.kind == Some(EntryKind::Tool)
        && entry.approval.is_none()
        && entry.tool_done
        && !entry.tool_error
        && matches!(
            entry.disposition,
            None | Some(OperationDisposition::Succeeded)
        )
        && matches!(
            entry.effect_certainty,
            None | Some(EffectCertainty::Completed)
        )
        && entry.stop_reason.is_none()
}

fn summary(count: usize, width: usize) -> Line<'static> {
    // Never wrap a run summary, even on a narrow terminal. The count comes first.
    let text = format!("{count} tools completed · Ctrl+O to expand");
    let mut remaining = width;
    let text: String = text
        .chars()
        .take_while(|ch| {
            let cells = ch.width().unwrap_or(0);
            if cells > remaining {
                return false;
            }
            remaining -= cells;
            true
        })
        .collect();
    Line::from(Span::styled(
        text,
        Style::default().fg(Color::Cyan).add_modifier(Modifier::DIM),
    ))
}

/// Layout shared by the pure renderer and cached viewport/scroll calculations.
/// Empty entries remain run boundaries, even when they produce no visible rows.
pub(super) fn blocks(entries: &[Entry], details: bool, width: usize) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut index = 0;
    let mut previous_tool = false;
    while index < entries.len() {
        let entry = &entries[index];
        let mut end = index + 1;
        if !details && successful(entry) {
            while end < entries.len() && successful(&entries[end]) {
                end += 1;
            }
        }
        let tool = entry.kind == Some(EntryKind::Tool) && entry.approval.is_none();
        // Mirror entry_lines' only empty projection, without parsing markdown twice.
        let visible = entry.approval.is_some()
            || matches!(entry.kind, Some(EntryKind::Tool | EntryKind::LocalCommand))
            || !entry.raw.is_empty();
        if visible {
            blocks.push(Block {
                range: index..end,
                separator: !blocks.is_empty() && (details || !tool || !previous_tool),
                summary: (end - index > 1).then(|| summary(end - index, width)),
            });
            previous_tool = tool;
        }
        index = end;
    }
    blocks
}
