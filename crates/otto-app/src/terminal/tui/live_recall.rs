//! Local transcript projection of automatic recall.

use otto_core::agent::memory::live::{LiveRecall, RecallOutcome};
use ratatui::{
    style::{Modifier, Style},
    text::Line,
};

use super::{entries::Entry, gutter};

pub(super) fn apply(entries: &mut Vec<Entry>, recall: LiveRecall) {
    let id = format!("live-recall:{}", recall.message_id);
    if entries.iter().any(|entry| entry.id == id) {
        return;
    }
    entries.push(Entry {
        id,
        recall: Some(recall),
        ..Entry::default()
    });
}

/// Keep already displayed projections on a same-session refresh, anchored by
/// the original message ID (never by prompt text). Nothing is replayed from disk.
pub(super) fn retain(entries: &mut Vec<Entry>, previous: &[Entry]) {
    for entry in previous {
        if let Some(recall) = &entry.recall
            && let Some(anchor) = entries
                .iter()
                .rposition(|row| row.user_message_id == recall.message_id)
        {
            entries.insert(anchor + 1, entry.clone());
        }
    }
}

pub(super) fn lines(recall: &LiveRecall, width: usize) -> Vec<Line<'static>> {
    let mut rows = vec![Line::from("Memory recall (not proof of send)")];
    match &recall.outcome {
        RecallOutcome::NotRun => rows.push(Line::from("Recall not run")),
        RecallOutcome::Failed => rows.push(Line::from("Recall failed")),
        RecallOutcome::Returned(0) => rows.push(Line::from("No memories returned")),
        RecallOutcome::Returned(count) => {
            rows.push(Line::from(format!("Returned ({count})")));
        }
    }
    gutter::block(
        &rows,
        "·",
        Style::default().add_modifier(Modifier::DIM),
        width,
    )
}

#[cfg(test)]
mod tests;
