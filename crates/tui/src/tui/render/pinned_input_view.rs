//! Rows above the composer for inputs that are not yet in the transcript.
use ratatui::text::Line;
use unicode_width::UnicodeWidthChar;

use super::composer_view::queued_banner_style;
use crate::tui::app::{App, InputPhase, PinnedRow};
use crate::tui::layout::escape_single_line_text;

/// Most item rows shown, counting the `+K more` row.
const MAX_ITEM_ROWS: usize = 4;

/// The header and item rows of the pinned inputs, at most `max_rows` rows
/// of `width` columns. Uncertain rows come first, then the Sending row, then
/// the queue in order.
pub(super) fn pinned_input_lines(app: &App, width: u16, max_rows: usize) -> Vec<Line<'static>> {
    let rows = app.pinned_inputs.rows(&app.queued_input);
    let queued = rows
        .iter()
        .filter(|row| row.phase == InputPhase::Queued)
        .count();
    // The header is dropped when it would leave a single row for several items.
    let header = queued > 0 && (max_rows >= 3 || rows.len() < max_rows);
    let item_rows = MAX_ITEM_ROWS.min(max_rows.saturating_sub(usize::from(header)));
    if rows.is_empty() || item_rows == 0 {
        return Vec::new();
    }
    let style = queued_banner_style();
    let width = usize::from(width);
    let mut texts = Vec::new();
    if header {
        texts.push(format!("Queued {queued} · Ctrl+U withdraw next"));
    }
    if rows.len() <= item_rows {
        texts.extend(rows.iter().map(row_text));
    } else {
        texts.extend(rows[..item_rows - 1].iter().map(row_text));
        texts.push(format!("+{} more", rows.len() - (item_rows - 1)));
    }
    texts
        .into_iter()
        .map(|text| Line::styled(clip(&text, width), style))
        .collect()
}

fn row_text(row: &PinnedRow) -> String {
    let first = row.text.split('\n').next().unwrap_or_default();
    let more = if row.text.contains('\n') { "…" } else { "" };
    let text = format!("{}{more}", escape_single_line_text(first));
    match (&row.input_id, row.phase) {
        (Some(id), InputPhase::Sending) => format!("[{id}] sending · {text}"),
        (Some(id), InputPhase::Uncertain) => format!("[{id}] uncertain · /inputs · {text}"),
        (Some(id), InputPhase::Queued) => format!("[{id}] {text}"),
        (None, _) => text,
    }
}

/// Cuts `text` to `width` display columns, ending with `…` when it was cut.
fn clip(text: &str, width: usize) -> String {
    let total: usize = text.chars().map(|ch| ch.width().unwrap_or(0)).sum();
    if total <= width {
        return text.to_owned();
    }
    let mut out = String::new();
    let mut used = 0;
    for ch in text.chars() {
        let ch_width = ch.width().unwrap_or(0);
        if used + ch_width > width.saturating_sub(1) {
            break;
        }
        out.push(ch);
        used += ch_width;
    }
    out.push('…');
    out
}

#[cfg(test)]
mod tests;
