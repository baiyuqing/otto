//! Local transcript projection of automatic recall.

use otto_agent::memory::live::{LiveRecall, RecallOutcome};
use ratatui::{
    style::{Modifier, Style},
    text::Line,
};

use super::{entries::Entry, gutter};

pub(super) fn apply(entries: &mut Vec<Entry>, recall: LiveRecall) {
    let id = format!("live-recall:{}", recall.message_id);
    if let Some(entry) = entries.iter_mut().find(|entry| entry.id == id) {
        entry.recall = Some(recall);
        return;
    }
    entries.push(Entry {
        id,
        recall: Some(recall),
        ..Entry::default()
    });
}

// A canceled or failed turn may never publish its final report.
pub(super) fn finish_pending(entries: &mut [Entry]) {
    for recall in entries.iter_mut().filter_map(|entry| entry.recall.as_mut()) {
        recall.finished = true;
    }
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
    let mut rows = vec![Line::from("Memory lookup")];
    match &recall.outcome {
        RecallOutcome::NotRun => rows.push(Line::from("Lookup skipped")),
        RecallOutcome::Failed => rows.push(Line::from("Lookup failed")),
        RecallOutcome::Returned(0) => rows.push(Line::from("No memories found")),
        RecallOutcome::Returned(count) => {
            let noun = if *count == 1 { "memory" } else { "memories" };
            rows.push(Line::from(format!("Plugin returned {count} {noun}")));
            for record in &recall.records {
                let status = match record.used {
                    Some(true) => "Used (assistant reported)",
                    Some(false) => "Not used (assistant reported)",
                    None if recall.finished => "Not reported",
                    None => "Awaiting report",
                };
                let id = super::layout::escape_single_line_text(&record.id);
                rows.push(Line::from(format!("  {id} · {status}")));
            }
            if recall.records.is_empty() {
                rows.push(Line::from(
                    "See /context → Last sent to check what was sent to the model.",
                ));
            }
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
