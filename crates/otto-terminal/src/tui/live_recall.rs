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

pub(super) fn lines(recall: &LiveRecall, details: bool, width: usize) -> Vec<Line<'static>> {
    let mut rows = vec![Line::from("Memory recall (not proof of send)")];
    match &recall.outcome {
        RecallOutcome::NotRun => rows.push(Line::from("Recall not run")),
        RecallOutcome::Failed => rows.push(Line::from("Recall failed")),
        RecallOutcome::Returned(records) if records.is_empty() => {
            rows.push(Line::from("No memories returned"));
        }
        RecallOutcome::Returned(records) => {
            for (standing, label) in [(true, "Standing"), (false, "Returned")] {
                let count = records
                    .iter()
                    .filter(|record| record.standing == standing)
                    .count();
                rows.push(Line::from(format!("{label} ({count})")));
                for record in records.iter().filter(|record| record.standing == standing) {
                    if let Some(text) = &record.text {
                        rows.push(Line::from(format!("• {}", text.title())));
                        if details && text.body() != text.title() {
                            rows.extend(
                                text.body()
                                    .lines()
                                    .map(|line| Line::from(format!("  {line}"))),
                            );
                        }
                    } else {
                        rows.push(Line::from("• Record details unavailable"));
                    }
                }
            }
            if !details
                && records.iter().any(|row| {
                    row.text
                        .as_ref()
                        .is_some_and(|text| text.body() != text.title())
                })
            {
                rows.push(Line::from("Ctrl+O for recall details"));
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
