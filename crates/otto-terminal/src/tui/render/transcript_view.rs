//! Draws the scrolled transcript, the startup logo, queued messages and the thinking line.
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::{Line, Text};
use ratatui::widgets::{Paragraph, StatefulWidget, Widget};

use crate::tui::app::{App, TurnStatus};
use crate::tui::entries::{Entry, EntryKind};
use crate::tui::transcript::{self, render_cache::RenderCache};
use crate::tui::transcript_selection::TranscriptSelection;

pub(super) const STARTUP_LOGO: &str = "     ____  __  __\n    / __ \\/ /_/ /____\n   / /_/ / __/ __/ __ \\\n   \\____/\\__/\\__/\\____/";

/// The transcript rows of one frame.
pub(super) struct TranscriptView<'a> {
    pub(super) entries: &'a [Entry],
    pub(super) show_details: bool,
    /// Messages not yet part of the transcript, already formatted as rows.
    pub(super) pending: Vec<String>,
    pub(super) thinking: Option<TurnStatus>,
    /// `None` follows the bottom of the transcript.
    pub(super) scroll: Option<u16>,
}

/// State the renderer writes while laying the transcript out.
pub(super) struct TranscriptState<'s> {
    pub(super) cache: &'s mut RenderCache,
    /// Bottom of the layout; the scroll keys use it to turn "following" into
    /// an absolute offset.
    pub(super) max_scroll: &'s mut u16,
    pub(super) selection: &'s mut TranscriptSelection,
}

/// Steering and queued-input messages shown under the transcript, as
/// `[Sent to current turn] ...`, `[Queued for current turn] ...` and
/// `[Queued next input] ...`.
pub(super) fn pending_messages(app: &App) -> Vec<String> {
    app.pending_steers
        .iter()
        .map(|message| {
            let label = if message.status == otto_core::agent::steering::Status::Delivered {
                "Sent to current turn"
            } else {
                "Queued for current turn"
            };
            format!("[{label}] {}", message.text)
        })
        .chain(
            app.queued_input
                .text()
                .filter(|_| app.queued_input.local_input_id().is_none())
                .map(|text| format!("[Queued next input] {text}")),
        )
        .collect()
}

impl<'a> StatefulWidget for TranscriptView<'a> {
    type State = TranscriptState<'a>;

    fn render(self, area: Rect, buf: &mut Buffer, state: &mut TranscriptState<'a>) {
        let width = area.width as usize;
        let height = area.height as usize;
        state.cache.sync(self.entries, self.show_details, width);
        let cache = &*state.cache;
        // An empty transcript shows the logo in place of the cached rows.
        let logo: Vec<Line<'static>> = if cache.row_count() == 0 {
            STARTUP_LOGO
                .lines()
                .map(|line| Line::from(line.to_string()))
                .collect()
        } else {
            Vec::new()
        };
        let head_rows = logo.len().max(cache.row_count());
        let mut trailing: Vec<Line<'static>> = Vec::new();
        for text in self.pending {
            trailing.push(Line::default());
            trailing.extend(transcript::lines(
                &[Entry {
                    kind: Some(EntryKind::User),
                    raw: text,
                    ..Default::default()
                }],
                false,
                width,
            ));
        }
        if let Some(status) = self.thinking {
            if head_rows > 0 || !trailing.is_empty() {
                trailing.push(Line::default());
            }
            trailing.push(super::thinking_line(&status));
        }

        let total_rows = (head_rows + trailing.len()).min(u16::MAX as usize) as u16;
        let bottom = total_rows.saturating_sub(area.height);
        // The scroll keys need the bottom this layout produced to turn
        // "following" into an absolute offset; nothing outside the renderer
        // knows how the entries wrap at this width.
        *state.max_scroll = bottom;
        let top = self.scroll.map_or(bottom, |top| top.min(bottom)) as usize;
        state
            .selection
            .viewport(area, top, cache.row_count(), self.show_details);
        let window_end = top + height;
        // Only the visible rows are cloned out of the cache.
        let mut window = cache.rows(top..window_end);
        window.extend(logo.into_iter().skip(top).take(height));
        let trailing_needed = window_end.saturating_sub(head_rows.max(top));
        window.extend(
            trailing
                .into_iter()
                .skip(top.saturating_sub(head_rows))
                .take(trailing_needed),
        );
        // No `Wrap`: `transcript` already broke every row to `area.width` so it
        // could keep a gutter marker on each one, and re-wrapping here would
        // split those rows again and lose the alignment.
        Paragraph::new(Text::from(window)).render(area, buf);
        state.selection.highlight(buf);
    }
}
